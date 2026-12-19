import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { toast } from "sonner";
import { setCellDraft } from "../cell-draft";
import {
  acpOf,
  agentOf,
  attachmentOf,
  cellKind,
  quizOf,
  type Quiz,
} from "../cell-kinds";
import {
  ImageCellEditor,
  ImageCellView,
  KindIcon,
  MarkdownBlock,
  PlanCellContent,
} from "../cell-renderers";
import { AgentCell } from "../agent-cell";
import { AcpCell } from "../acp-cell";
import { QuizCellEditor, QuizView } from "../quiz-cell";
import { DemoAttachment, DemoCellEditor } from "../demo-attachment";
import { WikiMarkdownEditor } from "../markdown-editor";
import {
  getCells,
  patchCanvas,
  uploadAttachment,
  putCells,
  type CanvasEdge,
  type CanvasEdgeInput,
  type CellLayout,
  type CellLayoutPatch,
  type EdgeStyle,
  type PutCellInput,
  type WikiCell,
  type WikiCells,
} from "../wiki-api";
import {
  getWikiPreferences,
  useWikiPreferences,
} from "../wiki-preferences";
import type { WikiEntry } from "../wiki-types";
import { resolveCellRects } from "./auto-layout";
import { CanvasChrome } from "./canvas-chrome";
import { CanvasEdgesLayer } from "./canvas-edges-layer";
import { CanvasFloatingMenu } from "./canvas-floating-menu";
import { CanvasHistory } from "./canvas-history";
import { CanvasNodeShell, type CellEditActions, type ResizeHandle } from "./canvas-node-shell";
import {
  buildPresetTree,
  dockLeaf,
  equalizeTree,
  parseTileNode,
  promoteToMaster,
  reconcileTileTree,
  toggleLeafSplitDirection,
  updateSplitRatio,
  type DropZone,
  type TileNode,
  type TilingPreset,
} from "./canvas-tiling-tree";
import { CanvasTilingView } from "./canvas-tiling-view";
import { findSnapPort, oppositeSide, type ConcreteSide } from "./edge-geometry";
import { computeSnapping } from "./snap-engine";
import {
  bboxContains,
  bboxIntersects,
  cellKey,
  clamp,
  defaultNodeDimensions,
  expandBBox,
  gridSpacingForZoom,
  isLiveCellKind,
  MAX_ZOOM,
  MIN_NODE_HEIGHT,
  MIN_NODE_WIDTH,
  MIN_ZOOM,
  OBJECT_SNAP_DISTANCE,
  rectToBBox,
  unionBBoxes,
  ZOOM_BREAKPOINT,
  type BBox,
  type CanvasSnapshot,
  type DraggingConnection,
  type Point,
  type Rect,
  type SnapGuide,
  type ViewportState,
} from "./types";

const ExcalidrawCellEditor = lazy(() => import("../excalidraw-cell").then(module => ({ default: module.ExcalidrawCellEditor })));
const ExcalidrawCellView = lazy(() => import("../excalidraw-cell").then(module => ({ default: module.ExcalidrawCellView })));

const VIEWPORT_STORAGE_PREFIX = "autonomics:wiki-canvas-vp:";
const TILING_STORAGE_PREFIX = "autonomics:wiki-canvas-tiling:";
const HEIGHTS_STORAGE_PREFIX = "autonomics:wiki-canvas-heights:";
const MAXIMIZE_GAP = 10;
const MAXIMIZE_TOP_GAP = 32;

type SavedMeasuredHeights = Record<string, { h: number; w: number }>;

function loadSavedMeasuredHeights(entryId: string): SavedMeasuredHeights {
  try {
    const raw = window.localStorage.getItem(HEIGHTS_STORAGE_PREFIX + entryId);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const out: SavedMeasuredHeights = {};
    for (const [id, value] of Object.entries(parsed)) {
      if (
        value &&
        typeof value === "object" &&
        typeof (value as { h?: unknown }).h === "number" &&
        typeof (value as { w?: unknown }).w === "number" &&
        (value as { h: number }).h > 0 &&
        (value as { w: number }).w > 0
      ) {
        out[id] = { h: (value as { h: number }).h, w: (value as { w: number }).w };
      }
    }
    return out;
  } catch {
    return {};
  }
}

function saveMeasuredHeights(entryId: string, heights: SavedMeasuredHeights) {
  try {
    if (Object.keys(heights).length === 0) {
      window.localStorage.removeItem(HEIGHTS_STORAGE_PREFIX + entryId);
    } else {
      window.localStorage.setItem(HEIGHTS_STORAGE_PREFIX + entryId, JSON.stringify(heights));
    }
  } catch {
    // ignore storage errors
  }
}

type CanvasViewMode = "canvas" | "tiling";

type SavedTilingState = {
  mode: CanvasViewMode;
  preset: TilingPreset;
  tree: TileNode | null;
};

function loadSavedTiling(entryId: string): SavedTilingState | null {
  try {
    const raw = window.localStorage.getItem(TILING_STORAGE_PREFIX + entryId);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const mode: CanvasViewMode = parsed.mode === "tiling" ? "tiling" : "canvas";
    const preset: TilingPreset = parsed.preset === "master-stack" ? "master-stack" : "bsp";
    const tree = parseTileNode(parsed.tree);
    return { mode, preset, tree };
  } catch {
    return null;
  }
}

function saveTilingState(entryId: string, state: SavedTilingState) {
  try {
    window.localStorage.setItem(TILING_STORAGE_PREFIX + entryId, JSON.stringify(state));
  } catch {
    // ignore storage errors
  }
}

const LEGACY_ID_PREFIX = "__legacy__:";
const isTransientId = (id?: string | null) => !id || id.startsWith(LEGACY_ID_PREFIX);

const outgoingCell = (cell: WikiCell): PutCellInput => ({
  id: isTransientId(cell.id) ? undefined : cell.id,
  kind: cell.kind,
  body: cell.body,
  stored: Boolean(cell.stored),
  layout: cell.layout,
});

const shownOf = (cells: WikiCell[]) => cells.filter((cell) => !cell.stored);

const NON_TEXT_INPUT_TYPES = new Set([
  "range",
  "checkbox",
  "radio",
  "button",
  "submit",
  "reset",
  "color",
  "file",
  "image",
]);

/** The image files on a clipboard, as files rather than inline data. */
function clipboardImageFiles(data: DataTransfer | null): File[] {
  if (!data) return [];
  const fromItems = Array.from(data.items ?? [])
    .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
    .map((item) => item.getAsFile())
    .filter((file): file is File => file !== null);
  return fromItems.length > 0 ? fromItems : Array.from(data.files ?? []).filter((file) => file.type.startsWith("image/"));
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  if (tag === "TEXTAREA" || tag === "SELECT") return true;
  if (tag === "INPUT") {
    return !NON_TEXT_INPUT_TYPES.has((target.getAttribute("type") ?? "text").toLowerCase());
  }
  return Boolean(target.closest(".wiki-md-editor"));
}

function loadSavedViewport(entryId: string): ViewportState | null {
  try {
    const raw = window.localStorage.getItem(VIEWPORT_STORAGE_PREFIX + entryId);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<ViewportState>;
    if (typeof parsed.x === "number" && typeof parsed.y === "number" && typeof parsed.zoom === "number") {
      return { x: parsed.x, y: parsed.y, zoom: clamp(parsed.zoom, MIN_ZOOM, MAX_ZOOM) };
    }
  } catch {
    // ignore storage errors
  }
  return null;
}

function saveViewport(entryId: string, vp: ViewportState) {
  try {
    window.localStorage.setItem(VIEWPORT_STORAGE_PREFIX + entryId, JSON.stringify(vp));
  } catch {
    // ignore storage errors
  }
}

export type StoredCellsBridge = {
  stored: WikiCell[];
  restore: (cell: WikiCell, pos?: Point) => void;
  discard: (cell: WikiCell) => void;
};

export function WikiCanvas({
  entry,
  onOpenEntry,
  onMissingLink,
  onSaved,
  onStoredBridgeChange,
}: {
  entry: WikiEntry;
  onOpenEntry: (id: string, newTab: boolean) => void;
  onMissingLink: (target: string) => void;
  onSaved: () => void;
  onStoredBridgeChange?: (bridge: StoredCellsBridge) => void;
}) {
  const onSavedRef = useRef(onSaved);
  onSavedRef.current = onSaved;
  const wrapperRef = useRef<HTMLDivElement>(null);
  const [wrapperSize, setWrapperSize] = useState<{ width: number; height: number }>({ width: 1000, height: 700 });

  const [doc, setDoc] = useState<WikiCells | null>(null);
  const [edges, setEdges] = useState<CanvasEdge[]>([]);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  // Camera state (current + smooth target via rAF)
  const [viewport, setViewport] = useState<ViewportState>({ x: 0, y: 0, zoom: 0 });
  const vpRef = useRef<ViewportState>({ x: 0, y: 0, zoom: 0 });
  const targetVpRef = useRef<ViewportState>({ x: 0, y: 0, zoom: 0 });
  const zoomCenterRef = useRef<Point | null>(null);
  const rafRef = useRef<number>(0);
  const lastFrameTimeRef = useRef<number>(0);

  // Selection, focus, editing, dragging
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [selectedEdgeId, setSelectedEdgeId] = useState<string | null>(null);
  const [editingCellId, setEditingCellId] = useState<string | null>(null);
  const editingCellIdRef = useRef<string | null>(null);
  editingCellIdRef.current = editingCellId;
  const editSessionKeyRef = useRef(0);
  const uploadInsertChainRef = useRef<Promise<void>>(Promise.resolve());
  const [editingEdgeId, setEditingEdgeId] = useState<string | null>(null);
  const [maximizedCellId, setMaximizedCellId] = useState<string | null>(null);
  const preMaximizeViewportRef = useRef<ViewportState | null>(null);
  const maximizeAnchorRef = useRef<{ cellId: string; cx: number; cy: number } | null>(null);
  const pointerInsideRef = useRef(false);
  // Last screen position over the canvas; pasted or dropped files land here.
  const lastPointerRef = useRef<Point | null>(null);
  const hoveredCellIdRef = useRef<string | null>(null);
  const [draft, setDraft] = useState("");
  const [uploading, setUploading] = useState(false);
  const draftRef = useRef("");
  draftRef.current = draft;
  const editOpenRef = useRef(false);

  const [isDragging, setIsDragging] = useState(false);
  const [isHoldingSpace, setIsHoldingSpace] = useState(false);
  const [draggingNodeIds, setDraggingNodeIds] = useState<Set<string>>(() => new Set());
  const [snapGuides, setSnapGuides] = useState<SnapGuide[]>([]);
  const [marquee, setMarquee] = useState<BBox | null>(null);
  const [draggingConn, setDraggingConn] = useState<DraggingConnection | null>(null);
  const [connectionDropMenu, setConnectionDropMenu] = useState<{
    fromCellId: string;
    fromSide: ConcreteSide;
    worldPos: Point;
    screenPos: Point;
  } | null>(null);
  const [ghostNode, setGhostNode] = useState<{ kind: string; rect: Rect } | null>(null);

  // Settings & View Mode (Free Canvas vs BSP / Master-Stack Tiling)
  const wikiPrefs = useWikiPreferences();
  const [snapToGrid, setSnapToGrid] = useState(() => getWikiPreferences().snap_to_grid);
  const [snapToObjects, setSnapToObjects] = useState(() => getWikiPreferences().snap_to_objects);
  const [readonly, setReadonly] = useState(() => getWikiPreferences().default_readonly);
  const [viewMode, setViewMode] = useState<CanvasViewMode>(
    () => loadSavedTiling(entry.id)?.mode ?? getWikiPreferences().default_view_mode,
  );
  const [tilingPreset, setTilingPreset] = useState<TilingPreset>(
    () => loadSavedTiling(entry.id)?.preset ?? getWikiPreferences().default_tiling_preset,
  );
  const [tileTree, setTileTree] = useState<TileNode | null>(() => loadSavedTiling(entry.id)?.tree ?? null);

  useEffect(() => {
    setSnapToGrid(wikiPrefs.snap_to_grid);
  }, [wikiPrefs.snap_to_grid]);

  useEffect(() => {
    setSnapToObjects(wikiPrefs.snap_to_objects);
  }, [wikiPrefs.snap_to_objects]);

  useEffect(() => {
    setReadonly(wikiPrefs.default_readonly);
  }, [wikiPrefs.default_readonly]);

  // Auto-measured heights for unfixed-height cards
  const measuredHeightsRef = useRef<Map<string, number>>(new Map());
  const savedHeightsRef = useRef<SavedMeasuredHeights>({});
  const heightsSaveTimerRef = useRef<number | null>(null);
  const [measureVersion, setMeasureVersion] = useState(0);

  // Local undo/redo history for canvas operations
  const historyRef = useRef(new CanvasHistory());
  const [historyTick, setHistoryTick] = useState(0);

  // Sync & write serialization
  const latestRef = useRef<{ mtime: number; cells: WikiCell[]; edges: CanvasEdge[] } | null>(null);
  const writingRef = useRef(false);
  const loadedForRef = useRef<string | null>(null);
  const needsInitialFitRef = useRef(false);
  const patchTimerRef = useRef<number | null>(null);
  const pendingLayoutPatchesRef = useRef<Map<string, CellLayoutPatch>>(new Map());
  const pendingEdgeUpsertsRef = useRef<Map<string, CanvasEdgeInput>>(new Map());
  const pendingEdgeDeletesRef = useRef<Set<string>>(new Set());

  const patternId = useMemo(() => `wiki-canvas-dots-${entry.id.slice(0, 8)}`, [entry.id]);

  // Observe wrapper size
  useEffect(() => {
    const el = wrapperRef.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        setWrapperSize({ width: rect.width, height: rect.height });
      }
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Coordinate conversions
  const screenToWorld = useCallback(
    (clientX: number, clientY: number): Point => {
      const el = wrapperRef.current;
      const rect = el?.getBoundingClientRect() ?? { left: 0, top: 0, width: wrapperSize.width, height: wrapperSize.height };
      const domX = clientX - (rect.left + rect.width / 2);
      const domY = clientY - (rect.top + rect.height / 2);
      const vp = vpRef.current;
      const scale = Math.pow(2, vp.zoom);
      return { x: vp.x + domX / scale, y: vp.y + domY / scale };
    },
    [wrapperSize.width, wrapperSize.height],
  );

  const worldToScreenLocal = useCallback(
    (world: Point): Point => {
      const vp = vpRef.current;
      const scale = Math.pow(2, vp.zoom);
      return {
        x: wrapperSize.width / 2 + (world.x - vp.x) * scale,
        y: wrapperSize.height / 2 + (world.y - vp.y) * scale,
      };
    },
    [wrapperSize.width, wrapperSize.height],
  );

  // Smooth rAF camera loop
  const scheduleCameraFrame = useCallback(() => {
    if (rafRef.current) return;
    lastFrameTimeRef.current = performance.now();
    const tick = (now: number) => {
      rafRef.current = 0;
      const dt = Math.min(64, Math.max(1, now - lastFrameTimeRef.current));
      lastFrameTimeRef.current = now;

      const cur = vpRef.current;
      const tgt = targetVpRef.current;
      tgt.zoom = clamp(tgt.zoom, MIN_ZOOM, MAX_ZOOM);

      const factor = Math.pow(0.984, dt);
      let alpha = 1 - factor;
      const dZoom = tgt.zoom - cur.zoom;
      if (Math.abs(dZoom) < 0.004) alpha = 1;

      let nextZoom = cur.zoom;
      let nextX = cur.x;
      let nextY = cur.y;
      const oldScale = Math.pow(2, cur.zoom);

      if (dZoom !== 0) {
        nextZoom = cur.zoom + dZoom * alpha;
        const newScale = Math.pow(2, nextZoom);
        const zc = zoomCenterRef.current;
        if (zc) {
          nextX -= zc.x / newScale - zc.x / oldScale;
          nextY -= zc.y / newScale - zc.y / oldScale;
          tgt.x = nextX;
          tgt.y = nextY;
        }
      }

      const dx = tgt.x - nextX;
      const dy = tgt.y - nextY;
      nextX += Math.abs(dx) < 0.25 ? dx : dx * alpha;
      nextY += Math.abs(dy) < 0.25 ? dy : dy * alpha;

      const nextVp = { x: nextX, y: nextY, zoom: nextZoom };
      vpRef.current = nextVp;
      setViewport(nextVp);

      const done =
        Math.abs(tgt.x - nextVp.x) < 0.25 &&
        Math.abs(tgt.y - nextVp.y) < 0.25 &&
        Math.abs(tgt.zoom - nextVp.zoom) < 0.004;

      if (!done) {
        rafRef.current = window.requestAnimationFrame(tick);
      } else {
        vpRef.current = { ...tgt };
        setViewport({ ...tgt });
        zoomCenterRef.current = null;
        saveViewport(entry.id, tgt);
      }
    };
    rafRef.current = window.requestAnimationFrame(tick);
  }, [entry.id]);

  useEffect(() => {
    return () => {
      if (rafRef.current) window.cancelAnimationFrame(rafRef.current);
      if (patchTimerRef.current) window.clearTimeout(patchTimerRef.current);
      if (heightsSaveTimerRef.current) window.clearTimeout(heightsSaveTimerRef.current);
    };
  }, []);

  const setImmediateViewport = useCallback(
    (next: ViewportState) => {
      const clamped = { x: next.x, y: next.y, zoom: clamp(next.zoom, MIN_ZOOM, MAX_ZOOM) };
      vpRef.current = clamped;
      targetVpRef.current = { ...clamped };
      zoomCenterRef.current = null;
      setViewport(clamped);
      saveViewport(entry.id, clamped);
    },
    [entry.id],
  );

  const zoomToBBox = useCallback(
    (box: BBox, immediate = false) => {
      const pad = 0.14;
      const bw = Math.max(120, box.maxX - box.minX);
      const bh = Math.max(120, box.maxY - box.minY);
      const sx = wrapperSize.width / (bw * (1 + pad));
      const sy = wrapperSize.height / (bh * (1 + pad));
      const targetScale = clamp(Math.min(sx, sy), Math.pow(2, MIN_ZOOM), 1);
      const next: ViewportState = {
        x: (box.minX + box.maxX) / 2,
        y: (box.minY + box.maxY) / 2,
        zoom: Math.log2(targetScale),
      };
      if (immediate) {
        setImmediateViewport(next);
      } else {
        targetVpRef.current = next;
        zoomCenterRef.current = null;
        scheduleCameraFrame();
      }
    },
    [wrapperSize.width, wrapperSize.height, scheduleCameraFrame, setImmediateViewport],
  );

  // Derived visible cells & resolved rects
  const visibleCells = useMemo(() => (doc ? shownOf(doc.cells) : []), [doc]);
  const storedCells = useMemo(() => (doc ? doc.cells.filter((c) => c.stored) : []), [doc]);

  const nodeRects = useMemo(() => {
    void measureVersion;
    return resolveCellRects(doc?.cells ?? [], measuredHeightsRef.current);
  }, [doc, measureVersion]);

  const snapshotOf = useCallback(
    (cells: WikiCell[], edgeList: CanvasEdge[]): CanvasSnapshot => {
      const rects = resolveCellRects(cells, measuredHeightsRef.current);
      const layouts: CanvasSnapshot["layouts"] = {};
      for (let i = 0; i < cells.length; i++) {
        const c = cells[i];
        if (c.stored || !c.id) continue;
        const r = rects.get(c.id);
        if (!r) continue;
        layouts[c.id] = {
          x: r.x,
          y: r.y,
          width: r.width,
          height: typeof c.layout?.height === "number" ? c.layout.height : null,
          color: c.layout?.color ?? "",
          z_index: c.layout?.z_index ?? 0,
          collapsed: Boolean(c.layout?.collapsed),
        };
      }
      return { layouts, edges: edgeList };
    },
    [],
  );

  // Fetch entry cells & edges
  const fetchDocument = useCallback(async () => {
    const raw = await getCells(entry.id);
    const normalizedCells = raw.cells.map((cell, idx) =>
      cell.id ? cell : { ...cell, id: `${LEGACY_ID_PREFIX}${idx}` },
    );
    const next: WikiCells = { ...raw, cells: normalizedCells };
    const nextEdges = next.edges ?? [];
    for (const cell of normalizedCells) {
      if (!cell.id || measuredHeightsRef.current.has(cell.id)) continue;
      const saved = savedHeightsRef.current[cell.id];
      if (!saved) continue;
      const width = cell.layout?.width ?? defaultNodeDimensions(cell.kind).width;
      if (Math.abs(saved.w - width) < 2) {
        measuredHeightsRef.current.set(cell.id, saved.h);
      }
    }
    latestRef.current = { mtime: next.mtime, cells: normalizedCells, edges: nextEdges };
    setDoc(next);
    setEdges(nextEdges);
    setError("");
    if (historyRef.current.canUndo() === false && historyRef.current.canRedo() === false) {
      historyRef.current.seed(snapshotOf(normalizedCells, nextEdges));
      setHistoryTick((t) => t + 1);
    }
  }, [entry.id, snapshotOf]);

  useEffect(() => {
    let cancelled = false;
    if (loadedForRef.current !== entry.id) {
      loadedForRef.current = entry.id;
      latestRef.current = null;
      if (heightsSaveTimerRef.current) {
        window.clearTimeout(heightsSaveTimerRef.current);
        heightsSaveTimerRef.current = null;
      }
      measuredHeightsRef.current.clear();
      savedHeightsRef.current = loadSavedMeasuredHeights(entry.id);
      historyRef.current.clear();
      setDoc(null);
      setEdges([]);
      setSelectedIds(new Set());
      setSelectedEdgeId(null);
      setEditingCellId(null);
      setEditingEdgeId(null);
      setMaximizedCellId(null);
      preMaximizeViewportRef.current = null;
      maximizeAnchorRef.current = null;
      setConnectionDropMenu(null);
      const prefs = getWikiPreferences();
      const savedTiling = loadSavedTiling(entry.id);
      setViewMode(savedTiling?.mode ?? prefs.default_view_mode);
      setTilingPreset(savedTiling?.preset ?? prefs.default_tiling_preset);
      setTileTree(savedTiling?.tree ?? null);
      setSnapToGrid(prefs.snap_to_grid);
      setSnapToObjects(prefs.snap_to_objects);
      setReadonly(prefs.default_readonly);
      const saved = loadSavedViewport(entry.id);
      if (saved) {
        setImmediateViewport(saved);
        needsInitialFitRef.current = false;
      } else {
        needsInitialFitRef.current = true;
      }
    }
    void fetchDocument().catch((cause: unknown) => {
      if (!cancelled) setError(String(cause));
    });
    return () => {
      cancelled = true;
    };
  }, [entry.id, entry.mtime, fetchDocument, setImmediateViewport]);

  // Initial zoom-to-fit for entries without saved viewport
  useEffect(() => {
    if (!needsInitialFitRef.current || !doc || wrapperSize.width <= 0) return;
    needsInitialFitRef.current = false;
    const boxes = Array.from(nodeRects.values()).map(rectToBBox);
    const union = unionBBoxes(boxes);
    if (union) {
      zoomToBBox(union, true);
    } else {
      setImmediateViewport({ x: 0, y: 0, zoom: 0 });
    }
  }, [doc, nodeRects, wrapperSize.width, zoomToBBox, setImmediateViewport]);

  // Tileable cells (all visible non-group cells) and BSP/Master-Stack tree reconciliation
  const tileableCells = useMemo(
    () => visibleCells.filter((c) => c.kind !== "group" && Boolean(c.id)),
    [visibleCells],
  );
  const tileableCellsById = useMemo(() => {
    const map = new Map<string, WikiCell>();
    for (const c of tileableCells) map.set(c.id, c);
    return map;
  }, [tileableCells]);
  const tileableIdsKey = useMemo(() => tileableCells.map((c) => c.id).join("\0"), [tileableCells]);
  const focusedTileCellId = useMemo(() => {
    if (selectedIds.size === 1) {
      const only = Array.from(selectedIds)[0];
      if (tileableCellsById.has(only)) return only;
    }
    return tileableCells[0]?.id ?? null;
  }, [selectedIds, tileableCells, tileableCellsById]);
  const focusedTileCellIdRef = useRef<string | null>(focusedTileCellId);
  focusedTileCellIdRef.current = focusedTileCellId;

  useEffect(() => {
    if (!doc) return;
    const ids = tileableIdsKey ? tileableIdsKey.split("\0") : [];
    const aspect = wrapperSize.width > 0 && wrapperSize.height > 0 ? wrapperSize.width / wrapperSize.height : 1.6;
    setTileTree((prev) => reconcileTileTree(prev, ids, tilingPreset, focusedTileCellIdRef.current, aspect));
  }, [doc, tileableIdsKey, tilingPreset, wrapperSize.height, wrapperSize.width]);

  useEffect(() => {
    if (!doc || loadedForRef.current !== entry.id) return;
    saveTilingState(entry.id, { mode: viewMode, preset: tilingPreset, tree: tileTree });
  }, [doc, entry.id, tileTree, tilingPreset, viewMode]);

  const handleChangeTilingPreset = useCallback(
    (preset: TilingPreset) => {
      setTilingPreset(preset);
      const ids = tileableCells.map((c) => c.id);
      const aspect = wrapperSize.width > 0 && wrapperSize.height > 0 ? wrapperSize.width / wrapperSize.height : 1.6;
      setTileTree(buildPresetTree(ids, preset, aspect));
    },
    [tileableCells, wrapperSize.height, wrapperSize.width],
  );

  const handleResizeTileSplit = useCallback((splitId: string, ratio: number) => {
    setTileTree((prev) => (prev ? updateSplitRatio(prev, splitId, ratio) : prev));
  }, []);

  const handleToggleTileSplitDirection = useCallback((cellId: string) => {
    setTileTree((prev) => (prev ? toggleLeafSplitDirection(prev, cellId) : prev));
  }, []);

  const handlePromoteTileToMaster = useCallback((cellId: string) => {
    setTileTree((prev) => (prev ? promoteToMaster(prev, cellId) : prev));
  }, []);

  const handleEqualizeTiles = useCallback(() => {
    setTileTree((prev) => (prev ? equalizeTree(prev) : prev));
  }, []);

  const handleDockTilePane = useCallback((sourceCellId: string, targetCellId: string, zone: DropZone) => {
    setTileTree((prev) => (prev ? dockLeaf(prev, sourceCellId, targetCellId, zone) : prev));
    setSelectedIds(new Set([sourceCellId]));
    setSelectedEdgeId(null);
  }, []);

  // Flush debounced lightweight canvas patch (layout / color / collapse / edges)
  const flushCanvasPatch = useCallback(async () => {
    if (patchTimerRef.current) {
      window.clearTimeout(patchTimerRef.current);
      patchTimerRef.current = null;
    }
    const current = latestRef.current;
    if (!current || writingRef.current) return;
    const cell_layouts = Array.from(pendingLayoutPatchesRef.current.values()).filter((p) => Boolean(p.id));
    const edges_upsert = Array.from(pendingEdgeUpsertsRef.current.values());
    const edge_ids_delete = Array.from(pendingEdgeDeletesRef.current.values());
    if (cell_layouts.length === 0 && edges_upsert.length === 0 && edge_ids_delete.length === 0) return;

    pendingLayoutPatchesRef.current.clear();
    pendingEdgeUpsertsRef.current.clear();
    pendingEdgeDeletesRef.current.clear();

    // If any cell still has no persisted id (legacy single-markdown entry), materialize via full putCells.
    if (current.cells.some((c) => isTransientId(c.id))) {
      writingRef.current = true;
      setSaving(true);
      try {
        const saved = await putCells(entry.id, current.mtime, current.cells.map(outgoingCell), current.edges);
        const savedEdges = saved.edges ?? [];
        latestRef.current = { mtime: saved.mtime, cells: saved.cells, edges: savedEdges };
        setDoc(saved);
        setEdges(savedEdges);
        onSavedRef.current();
      } catch (cause) {
        toast.error((cause as Error).message);
        void fetchDocument();
      } finally {
        writingRef.current = false;
        setSaving(false);
      }
      return;
    }

    writingRef.current = true;
    try {
      const res = await patchCanvas(entry.id, current.mtime, {
        cell_layouts,
        edges_upsert,
        edge_ids_delete,
      });
      if (latestRef.current) {
        latestRef.current = { ...latestRef.current, mtime: res.mtime, edges: res.edges };
      }
      setDoc((prev) => (prev ? { ...prev, mtime: res.mtime, edges: res.edges } : prev));
      setEdges(res.edges);
      onSavedRef.current();
    } catch (cause) {
      toast.error((cause as Error).message);
      void fetchDocument();
    } finally {
      writingRef.current = false;
    }
  }, [entry.id, fetchDocument]);

  const queueCanvasPatch = useCallback(
    (patch: { layouts?: CellLayoutPatch[]; edgesUpsert?: CanvasEdgeInput[]; edgeIdsDelete?: string[] }, immediate = false) => {
      for (const lp of patch.layouts ?? []) {
        const prev = pendingLayoutPatchesRef.current.get(lp.id);
        pendingLayoutPatchesRef.current.set(lp.id, { ...prev, ...lp });
      }
      for (const e of patch.edgesUpsert ?? []) {
        const key = e.id ?? `${e.from_cell_id}:${e.to_cell_id}:${Math.random()}`;
        pendingEdgeUpsertsRef.current.set(key, e);
        if (e.id) pendingEdgeDeletesRef.current.delete(e.id);
      }
      for (const id of patch.edgeIdsDelete ?? []) {
        pendingEdgeDeletesRef.current.add(id);
        pendingEdgeUpsertsRef.current.delete(id);
      }
      if (patchTimerRef.current) window.clearTimeout(patchTimerRef.current);
      if (immediate) {
        void flushCanvasPatch();
      } else {
        patchTimerRef.current = window.setTimeout(() => {
          void flushCanvasPatch();
        }, 260);
      }
    },
    [flushCanvasPatch],
  );

  // Full content write via PUT /cells
  const writeCells = useCallback(
    async (nextCells: PutCellInput[], nextEdges?: CanvasEdgeInput[]): Promise<WikiCells | null> => {
      if (patchTimerRef.current) {
        await flushCanvasPatch();
      }
      if (!latestRef.current || writingRef.current) return null;
      writingRef.current = true;
      setSaving(true);
      try {
        const prevCells = latestRef.current.cells;
        const saved = await putCells(entry.id, latestRef.current.mtime, nextCells, nextEdges);
        const savedEdges = saved.edges ?? [];
        latestRef.current = { mtime: saved.mtime, cells: saved.cells, edges: savedEdges };
        const curEditId = editingCellIdRef.current;
        if (curEditId && isTransientId(curEditId)) {
          const prevIdx = prevCells.findIndex((c) => c.id === curEditId);
          const materialized = prevIdx >= 0 ? saved.cells[prevIdx] : undefined;
          if (materialized?.id && materialized.id !== curEditId) {
            editingCellIdRef.current = materialized.id;
            setEditingCellId(materialized.id);
          }
        }
        setDoc(saved);
        setEdges(savedEdges);
        historyRef.current.push(snapshotOf(saved.cells, savedEdges));
        setHistoryTick((t) => t + 1);
        onSavedRef.current();
        return saved;
      } catch (cause) {
        toast.error((cause as Error).message);
        void fetchDocument();
        return null;
      } finally {
        writingRef.current = false;
        setSaving(false);
      }
    },
    [entry.id, fetchDocument, flushCanvasPatch, snapshotOf],
  );

  // Apply local layout updates optimistically
  const applyLocalLayouts = useCallback(
    (updates: Map<string, Partial<CellLayout>>, recordHistory = false, commit = false) => {
      setDoc((prev) => {
        if (!prev) return prev;
        const nextCells = prev.cells.map((cell) => {
          const patch = updates.get(cell.id);
          if (!patch) return cell;
          return { ...cell, layout: { ...cell.layout, ...patch } };
        });
        if (latestRef.current) {
          latestRef.current = { ...latestRef.current, cells: nextCells };
        }
        if (recordHistory) {
          historyRef.current.push(snapshotOf(nextCells, latestRef.current?.edges ?? []));
          setHistoryTick((t) => t + 1);
        }
        return { ...prev, cells: nextCells };
      });
      if (commit) {
        const patches: CellLayoutPatch[] = [];
        updates.forEach((u, id) => {
          patches.push({
            id,
            ...(typeof u.x === "number" ? { x: u.x } : {}),
            ...(typeof u.y === "number" ? { y: u.y } : {}),
            ...(typeof u.width === "number" ? { width: u.width } : {}),
            ...(typeof u.height === "number" ? { height: u.height } : {}),
            ...(u.height === null ? { clear_height: true } : {}),
            ...(u.color !== undefined ? { color: u.color } : {}),
            ...(typeof u.z_index === "number" ? { z_index: u.z_index } : {}),
            ...(typeof u.collapsed === "boolean" ? { collapsed: u.collapsed } : {}),
          });
        });
        queueCanvasPatch({ layouts: patches });
      }
    },
    [queueCanvasPatch, snapshotOf],
  );

  // Undo / Redo
  const applyHistorySnapshot = useCallback(
    (snap: CanvasSnapshot) => {
      const updates = new Map<string, Partial<CellLayout>>();
      for (const [id, l] of Object.entries(snap.layouts)) {
        updates.set(id, {
          x: l.x,
          y: l.y,
          width: l.width,
          height: l.height,
          color: l.color,
          z_index: l.z_index,
          collapsed: l.collapsed,
        });
      }
      applyLocalLayouts(updates, false, false);

      const curEdgeIds = new Set((latestRef.current?.edges ?? []).map((e) => e.id));
      const snapEdgeIds = new Set(snap.edges.map((e) => e.id));
      const toDelete = Array.from(curEdgeIds).filter((id) => !snapEdgeIds.has(id));
      setEdges(snap.edges);
      if (latestRef.current) latestRef.current = { ...latestRef.current, edges: snap.edges };

      const layoutPatches: CellLayoutPatch[] = Array.from(updates.entries()).map(([id, l]) => ({
        id,
        x: l.x ?? undefined,
        y: l.y ?? undefined,
        width: l.width ?? undefined,
        height: typeof l.height === "number" ? l.height : undefined,
        clear_height: l.height === null,
        color: l.color,
        z_index: l.z_index,
        collapsed: l.collapsed,
      }));
      queueCanvasPatch({ layouts: layoutPatches, edgesUpsert: snap.edges, edgeIdsDelete: toDelete }, true);
      setHistoryTick((t) => t + 1);
    },
    [applyLocalLayouts, queueCanvasPatch],
  );

  const handleUndo = useCallback(() => {
    const snap = historyRef.current.undo();
    if (snap) applyHistorySnapshot(snap);
  }, [applyHistorySnapshot]);

  const handleRedo = useCallback(() => {
    const snap = historyRef.current.redo();
    if (snap) applyHistorySnapshot(snap);
  }, [applyHistorySnapshot]);

  // Measured height callback
  const handleMeasuredHeight = useCallback(
    (cellId: string, height: number) => {
      const prev = measuredHeightsRef.current.get(cellId);
      if (prev !== undefined && Math.abs(prev - height) < 2) return;
      measuredHeightsRef.current.set(cellId, height);
      setMeasureVersion((v) => v + 1);
      const targetEntryId = entry.id;
      if (heightsSaveTimerRef.current) window.clearTimeout(heightsSaveTimerRef.current);
      heightsSaveTimerRef.current = window.setTimeout(() => {
        heightsSaveTimerRef.current = null;
        if (loadedForRef.current !== targetEntryId) return;
        const cells = latestRef.current?.cells ?? [];
        const snapshot: SavedMeasuredHeights = {};
        for (const cell of cells) {
          if (!cell.id || cell.stored) continue;
          const h = measuredHeightsRef.current.get(cell.id);
          if (typeof h === "number" && h > 0) {
            const w = cell.layout?.width ?? defaultNodeDimensions(cell.kind).width;
            snapshot[cell.id] = { h, w };
          }
        }
        savedHeightsRef.current = snapshot;
        saveMeasuredHeights(targetEntryId, snapshot);
      }, 250);
    },
    [entry.id],
  );

  // Cell creation at a specific world coordinate (and optional incoming edge)
  const createCellAt = useCallback(
    async (
      kind: string,
      worldPos: Point,
      options?: {
        body?: unknown;
        color?: string;
        size?: { width: number; height?: number | null };
        connectFrom?: { cellId: string; side: ConcreteSide };
        openEditor?: boolean;
      },
    ) => {
      const current = latestRef.current;
      if (!current) return null;
      const def = defaultNodeDimensions(kind);
      const width = options?.size?.width ?? def.width;
      const height = options?.size?.height !== undefined ? options.size.height : def.fixedHeight ? def.height : null;
      const maxZ = current.cells.reduce((acc, c) => Math.max(acc, c.layout?.z_index ?? 0), 0);
      const newId = crypto.randomUUID();
      const layout: CellLayout = {
        x: Math.round(worldPos.x),
        y: Math.round(worldPos.y),
        width,
        height,
        color: options?.color ?? (kind === "note" ? "3" : ""),
        z_index: maxZ + 1,
        collapsed: false,
      };
      const flow = shownOf(current.cells);
      const stored = current.cells.filter((c) => c.stored);
      const created: PutCellInput = {
        id: newId,
        kind,
        body: options?.body !== undefined ? options.body : cellKind(kind).emptyBody(),
        stored: false,
        layout,
      };
      const nextEdges: CanvasEdgeInput[] | undefined = options?.connectFrom
        ? [
            ...current.edges,
            {
              id: crypto.randomUUID(),
              from_cell_id: options.connectFrom.cellId,
              from_side: options.connectFrom.side,
              from_end: "none",
              to_cell_id: newId,
              to_side: oppositeSide(options.connectFrom.side),
              to_end: "arrow",
              label: "",
              color: "",
              style: "bezier",
            },
          ]
        : undefined;

      const currentRects = resolveCellRects(current.cells, measuredHeightsRef.current);
      const materializeLayout = (cell: WikiCell, idx: number): PutCellInput => {
        const out = outgoingCell(cell);
        if (out.layout && typeof out.layout.x === "number" && typeof out.layout.y === "number") {
          return out;
        }
        const r = currentRects.get(cellKey(cell, idx));
        if (!r) return out;
        return {
          ...out,
          layout: {
            x: Math.round(r.x),
            y: Math.round(r.y),
            width: Math.round(r.width),
            height: cell.layout?.height ?? null,
            color: cell.layout?.color ?? "",
            z_index: cell.layout?.z_index ?? 0,
            collapsed: Boolean(cell.layout?.collapsed),
          },
        };
      };
      const saved = await writeCells([...flow.map(materializeLayout), created, ...stored.map(outgoingCell)], nextEdges);
      if (saved) {
        setSelectedIds(new Set([newId]));
        setSelectedEdgeId(null);
        if (
          options?.openEditor !== false &&
          (kind === "md" || kind === "note" || kind === "group" || kind === "excalidraw"
            || (kind === "agent" && options?.body === undefined))
        ) {
          if (kind === "md" || kind === "note") {
            editOpenRef.current = true;
            editSessionKeyRef.current += 1;
            const initialText = String(options?.body ?? "");
            setDraft(initialText);
            setCellDraft(entry.id, initialText);
          }
          setEditingCellId(newId);
        }
      }
      return saved;
    },
    [entry.id, writeCells],
  );

  // Close editor helper
  const closeEdit = useCallback(() => {
    editOpenRef.current = false;
    setCellDraft(entry.id, null);
    setEditingCellId(null);
    // A drawing editor that opened maximized gives the viewport and focus back.
    if (drawingMaximizedRef.current) {
      drawingMaximizedRef.current = false;
      exitMaximizeRef.current?.();
    }
  }, [entry.id]);

  // A drawing is edited at 1:1: inside a scaled canvas the editor's pointer
  // coordinates would not match its own. Maximizing is declared below.
  const drawingMaximizedRef = useRef(false);
  const enterMaximizeRef = useRef<(cellId: string) => void>(() => {});
  const exitMaximizeRef = useRef<((options?: { restoreViewport?: boolean; focusWrapper?: boolean }) => void) | null>(null);

  // Start editing a cell
  const startEditCell = useCallback(
    (cellId: string) => {
      if (readonly) return;
      const target = visibleCells.find((c) => c.id === cellId);
      if (!target) return;
      setSelectedIds(new Set([cellId]));
      setSelectedEdgeId(null);
      const rect = nodeRects.get(cellId);
      if (rect && vpRef.current.zoom < ZOOM_BREAKPOINT + 0.15) {
        zoomToBBox(expandBBox(rectToBBox(rect), 60));
      }
      if (target.kind === "md" || target.kind === "note") {
        editOpenRef.current = true;
        editSessionKeyRef.current += 1;
        const text = String(target.body ?? "");
        setDraft(text);
        setCellDraft(entry.id, text);
      } else {
        editOpenRef.current = false;
        setCellDraft(entry.id, null);
      }
      if (target.kind === "excalidraw" && viewMode === "canvas") {
        drawingMaximizedRef.current = maximizedCellId !== cellId;
        enterMaximizeRef.current(cellId);
      }
      setEditingCellId(cellId);
    },
    [entry.id, maximizedCellId, nodeRects, readonly, viewMode, visibleCells, zoomToBBox],
  );

  // Update body of a single cell
  const updateCellBody = useCallback(
    async (cellId: string, body: unknown): Promise<boolean> => {
      const current = latestRef.current;
      if (!current) return false;
      const next = current.cells.map((c) => (c.id === cellId ? { ...c, body } : c));
      return (await writeCells(next.map(outgoingCell))) !== null;
    },
    [writeCells],
  );

  const commitTextEdit = useCallback(async () => {
    if (!editingCellId) return;
    const text = draftRef.current;
    if (!text.trim()) {
      toast.error("内容不能为空");
      return;
    }
    if (await updateCellBody(editingCellId, text)) {
      closeEdit();
    }
  }, [closeEdit, editingCellId, updateCellBody]);

  // Image upload while editing Markdown/Note creates an adjacent Image cell.
  // Chained so multi-image pastes serialize cleanly without colliding on writeCells.
  const handleEditorUploadedImage = useCallback(
    (meta: { attachment_id?: string; id?: string; filename: string }) => {
      const attachmentId = meta.attachment_id ?? meta.id ?? "";
      if (!attachmentId) return;
      const run = async () => {
        const activeId = editingCellIdRef.current;
        const current = latestRef.current;
        if (!activeId || !current) return;
        const rects = resolveCellRects(current.cells, measuredHeightsRef.current);
        const anchor = rects.get(activeId);
        const pos: Point = anchor ? { x: anchor.x + anchor.width + 40, y: anchor.y } : { x: 0, y: 0 };
        await createCellAt("image", pos, {
          body: { entry_id: entry.id, attachment_id: attachmentId, filename: meta.filename },
          openEditor: false,
        });
      };
      const next = uploadInsertChainRef.current.then(run, run);
      uploadInsertChainRef.current = next.then(() => undefined, () => undefined);
      return next;
    },
    [createCellAt, entry.id],
  );

  // Pasting or dropping image files on the canvas itself (not inside an open
  // editor, which handles its own paste) uploads each and creates an Image cell
  // under the cursor. Serialized on the same chain as editor uploads so they
  // never collide on writeCells.
  const handleCanvasImageFiles = useCallback(
    (files: File[], screenPos: Point | null) => {
      const images = files.filter((file) => file.type.startsWith("image/"));
      if (images.length === 0) return false;
      const base = screenPos ? screenToWorld(screenPos.x, screenPos.y) : { x: vpRef.current.x, y: vpRef.current.y };
      setUploading(true);
      const run = async (index: number) => {
        try {
          const meta = await uploadAttachment(entry.id, images[index]);
          const attachmentId = meta.attachment_id ?? meta.id ?? "";
          if (!attachmentId) throw new Error("empty attachment id");
          const def = defaultNodeDimensions("image");
          const offset = index * 40;
          await createCellAt("image", { x: base.x - def.width / 2 + offset, y: base.y - def.height / 2 + offset }, {
            body: { entry_id: entry.id, attachment_id: attachmentId, filename: meta.filename },
            openEditor: false,
          });
        } catch (cause) {
          toast.error(`${images[index].name}: ${(cause as Error).message}`);
        }
      };
      const next = images.reduce(
        (chain, _, index) => chain.then(() => run(index)),
        uploadInsertChainRef.current.catch(() => undefined),
      );
      uploadInsertChainRef.current = next.then(() => undefined, () => undefined);
      void next.finally(() => setUploading(false));
      return true;
    },
    [createCellAt, entry.id, screenToWorld],
  );

  useEffect(() => {
    if (readonly || viewMode !== "canvas") return;
    const onPaste = (e: ClipboardEvent) => {
      const wrapper = wrapperRef.current;
      if (!wrapper || e.defaultPrevented) return;
      if (wrapper.closest("[hidden], [inert], [aria-hidden='true']")) return;
      const target = e.target instanceof Element ? e.target : null;
      // Inside an editor or an interactive cell the component owns the paste.
      if (isEditableTarget(e.target) || isEditableTarget(document.activeElement)) return;
      if (target?.closest("[data-canvas-interactive='true'], .wiki-tiling-view")) return;
      if (!pointerInsideRef.current || maximizedCellId) return;
      if (handleCanvasImageFiles(clipboardImageFiles(e.clipboardData), lastPointerRef.current)) e.preventDefault();
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [handleCanvasImageFiles, maximizedCellId, readonly, viewMode]);

  // Hyprland-style window maximize: focus the cell at 1:1 scale and expand it in-place
  // to fill the canvas window without unmounting its content or mutating saved layout.
  const enterMaximize = useCallback(
    (cellId: string) => {
      const target = visibleCells.find((c) => c.id === cellId);
      if (!target || target.kind === "group") return;
      setSelectedIds(new Set([cellId]));
      setSelectedEdgeId(null);
      setConnectionDropMenu(null);
      setEditingEdgeId(null);

      if (viewMode === "canvas") {
        const rect = nodeRects.get(cellId);
        if (rect) {
          const cx = rect.x + rect.width / 2;
          const cy = rect.y + rect.height / 2;
          if (!maximizedCellId) {
            preMaximizeViewportRef.current = { ...targetVpRef.current };
          }
          maximizeAnchorRef.current = { cellId, cx, cy };
          targetVpRef.current = { x: cx, y: cy, zoom: 0 };
          zoomCenterRef.current = null;
          scheduleCameraFrame();
        }
      }
      setMaximizedCellId(cellId);
      wrapperRef.current?.focus({ preventScroll: true });
    },
    [maximizedCellId, nodeRects, scheduleCameraFrame, viewMode, visibleCells],
  );

  enterMaximizeRef.current = enterMaximize;

  const exitMaximize = useCallback(
    (options?: { restoreViewport?: boolean; focusWrapper?: boolean }) => {
      const shouldRestore = options?.restoreViewport !== false;
      const shouldFocus = options?.focusWrapper !== false;
      setMaximizedCellId(null);
      maximizeAnchorRef.current = null;
      if (shouldRestore && viewMode === "canvas" && preMaximizeViewportRef.current) {
        targetVpRef.current = { ...preMaximizeViewportRef.current };
        zoomCenterRef.current = null;
        scheduleCameraFrame();
      }
      preMaximizeViewportRef.current = null;
      if (shouldFocus) {
        wrapperRef.current?.focus({ preventScroll: true });
      }
    },
    [scheduleCameraFrame, viewMode],
  );
  exitMaximizeRef.current = exitMaximize;

  const toggleMaximize = useCallback(
    (cellId: string) => {
      if (maximizedCellId === cellId) {
        exitMaximize();
      } else {
        enterMaximize(cellId);
      }
    },
    [enterMaximize, exitMaximize, maximizedCellId],
  );

  // Store / restore / delete cells
  const storeCell = useCallback(
    (cellId: string) => {
      const current = latestRef.current;
      if (!current) return;
      const flow = shownOf(current.cells);
      if (flow.length <= 1) {
        toast.error("画布至少保留一个卡片");
        return;
      }
      if (editingCellId === cellId) closeEdit();
      if (maximizedCellId === cellId) exitMaximize({ focusWrapper: false });
      const target = flow.find((c) => c.id === cellId);
      if (!target) return;
      const nextFlow = flow.filter((c) => c.id !== cellId);
      const nextStored = [...current.cells.filter((c) => c.stored), { ...target, stored: true }];
      setSelectedIds(new Set());
      void writeCells([...nextFlow.map(outgoingCell), ...nextStored.map(outgoingCell)]);
    },
    [closeEdit, editingCellId, exitMaximize, maximizedCellId, writeCells],
  );

  const restoreStoredCell = useCallback(
    (cell: WikiCell, pos?: Point) => {
      const current = latestRef.current;
      if (!current) return;
      const targetPos = pos ?? { x: vpRef.current.x - 384, y: vpRef.current.y - 110 };
      const restored: WikiCell = {
        ...cell,
        stored: false,
        layout: {
          ...cell.layout,
          x: Math.round(targetPos.x),
          y: Math.round(targetPos.y),
        },
      };
      const flow = [...shownOf(current.cells), restored];
      const stored = current.cells.filter((c) => c.stored && c.id !== cell.id);
      void writeCells([...flow.map(outgoingCell), ...stored.map(outgoingCell)]);
    },
    [writeCells],
  );

  const discardStoredCell = useCallback(
    (cell: WikiCell) => {
      const current = latestRef.current;
      if (!current) return;
      const flow = shownOf(current.cells);
      const stored = current.cells.filter((c) => c.stored && c.id !== cell.id);
      void writeCells([...flow.map(outgoingCell), ...stored.map(outgoingCell)]);
    },
    [writeCells],
  );

  // Expose stored-cells bridge to ReadingView drawer
  useEffect(() => {
    onStoredBridgeChange?.({
      stored: storedCells,
      restore: restoreStoredCell,
      discard: discardStoredCell,
    });
  }, [storedCells, restoreStoredCell, discardStoredCell, onStoredBridgeChange]);

  const deleteSelection = useCallback(() => {
    if (readonly) return;
    if (selectedEdgeId) {
      const targetId = selectedEdgeId;
      setSelectedEdgeId(null);
      setEditingEdgeId(null);
      setEdges((prev) => {
        const next = prev.filter((e) => e.id !== targetId);
        if (latestRef.current) {
          latestRef.current = { ...latestRef.current, edges: next };
          historyRef.current.push(snapshotOf(latestRef.current.cells, next));
          setHistoryTick((t) => t + 1);
        }
        return next;
      });
      queueCanvasPatch({ edgeIdsDelete: [targetId] }, true);
      return;
    }
    const current = latestRef.current;
    if (!current || selectedIds.size === 0) return;
    const flow = shownOf(current.cells);
    const remaining = flow.filter((c) => !selectedIds.has(c.id));
    if (remaining.length === 0) {
      toast.error("画布至少保留一个卡片");
      return;
    }
    if (editingCellId && selectedIds.has(editingCellId)) closeEdit();
    if (maximizedCellId && selectedIds.has(maximizedCellId)) exitMaximize({ focusWrapper: false });
    setSelectedIds(new Set());
    const stored = current.cells.filter((c) => c.stored);
    void writeCells([...remaining.map(outgoingCell), ...stored.map(outgoingCell)]);
  }, [closeEdit, editingCellId, exitMaximize, maximizedCellId, queueCanvasPatch, readonly, selectedEdgeId, selectedIds, snapshotOf, writeCells]);

  const deleteCellById = useCallback(
    (cellId: string) => {
      if (readonly) return;
      const current = latestRef.current;
      if (!current) return;
      const flow = shownOf(current.cells);
      const remaining = flow.filter((c) => c.id !== cellId);
      if (remaining.length === 0) {
        toast.error("画布至少保留一个卡片");
        return;
      }
      if (editingCellId === cellId) closeEdit();
      if (maximizedCellId === cellId) exitMaximize({ focusWrapper: false });
      setSelectedIds((prev) => {
        if (!prev.has(cellId)) return prev;
        const next = new Set(prev);
        next.delete(cellId);
        return next;
      });
      const stored = current.cells.filter((c) => c.stored);
      void writeCells([...remaining.map(outgoingCell), ...stored.map(outgoingCell)]);
    },
    [closeEdit, editingCellId, exitMaximize, maximizedCellId, readonly, writeCells],
  );

  // Convert note <-> md
  const handleConvertNoteMd = useCallback(
    (cell: WikiCell) => {
      const current = latestRef.current;
      if (!current) return;
      const nextKind = cell.kind === "note" ? "md" : "note";
      const nextCells = current.cells.map((c) =>
        c.id === cell.id
          ? {
              ...c,
              kind: nextKind,
              layout: {
                ...c.layout,
                color: nextKind === "note" && !c.layout?.color ? "3" : c.layout?.color ?? "",
              },
            }
          : c,
      );
      void writeCells(nextCells.map(outgoingCell));
    },
    [writeCells],
  );

  // Wrap selected cells in a new group
  const handleGroupSelection = useCallback(() => {
    if (selectedIds.size === 0) return;
    const boxes: BBox[] = [];
    selectedIds.forEach((id) => {
      const r = nodeRects.get(id);
      if (r) boxes.push(rectToBBox(r));
    });
    const union = unionBBoxes(boxes);
    if (!union) return;
    const padded = expandBBox(union, 28);
    void createCellAt(
      "group",
      { x: padded.minX, y: padded.minY - 12 },
      {
        body: { label: "新分组" },
        size: { width: Math.round(padded.maxX - padded.minX), height: Math.round(padded.maxY - padded.minY + 12) },
        openEditor: true,
      },
    );
  }, [createCellAt, nodeRects, selectedIds]);

  // Edge mutations
  const upsertEdge = useCallback(
    (edge: CanvasEdge) => {
      setEdges((prev) => {
        const exists = prev.some((e) => e.id === edge.id);
        const next = exists ? prev.map((e) => (e.id === edge.id ? edge : e)) : [...prev, edge];
        if (latestRef.current) {
          latestRef.current = { ...latestRef.current, edges: next };
          historyRef.current.push(snapshotOf(latestRef.current.cells, next));
          setHistoryTick((t) => t + 1);
        }
        return next;
      });
      queueCanvasPatch({ edgesUpsert: [edge] }, true);
    },
    [queueCanvasPatch, snapshotOf],
  );

  // Zoom helpers
  const zoomBy = useCallback(
    (delta: number, centerDom?: Point) => {
      targetVpRef.current = {
        ...targetVpRef.current,
        zoom: clamp(targetVpRef.current.zoom + delta, MIN_ZOOM, MAX_ZOOM),
      };
      zoomCenterRef.current = centerDom ?? { x: 0, y: 0 };
      scheduleCameraFrame();
    },
    [scheduleCameraFrame],
  );

  const zoomToFitAll = useCallback(() => {
    const union = unionBBoxes(Array.from(nodeRects.values()).map(rectToBBox));
    if (union) zoomToBBox(union);
  }, [nodeRects, zoomToBBox]);

  const zoomToSelection = useCallback(() => {
    const boxes: BBox[] = [];
    selectedIds.forEach((id) => {
      const r = nodeRects.get(id);
      if (r) boxes.push(rectToBBox(r));
    });
    const union = unionBBoxes(boxes);
    if (union) zoomToBBox(union);
  }, [nodeRects, selectedIds, zoomToBBox]);

  // Wheel handler: intercept wheel/scroll inside any interactive cell boundary
  // (focused/editing/maximized cards and tiling mode); unfocused cards and
  // empty canvas pan/zoom the canvas normally unless a card is maximized.
  const handleWheel = useCallback(
    (event: WheelEvent) => {
      const wrapper = wrapperRef.current;
      if (!wrapper || isDragging || viewMode === "tiling") return;
      const targetEl = event.target instanceof Element ? event.target : null;
      if (targetEl?.closest("[data-canvas-interactive='true'], .wiki-tiling-view")) {
        event.stopPropagation();
        if (event.ctrlKey || event.metaKey) event.preventDefault();
        return;
      }
      if (maximizedCellId) {
        event.preventDefault();
        return;
      }
      const isZoomGesture = event.ctrlKey || event.metaKey || isHoldingSpace;
      event.preventDefault();
      let dx = event.deltaX;
      let dy = event.deltaY;
      if (event.deltaMode === 1) {
        dx *= 40;
        dy *= 40;
      } else if (event.deltaMode === 2) {
        dx *= 800;
        dy *= 800;
      }
      if (isZoomGesture) {
        const rect = wrapper.getBoundingClientRect();
        const domCenter = {
          x: event.clientX - (rect.left + rect.width / 2),
          y: event.clientY - (rect.top + rect.height / 2),
        };
        const deltaZoom = -dy / 260;
        zoomBy(deltaZoom, domCenter);
      } else {
        const scale = Math.pow(2, vpRef.current.zoom);
        if (event.shiftKey && dx === 0) {
          targetVpRef.current.x += dy / scale;
        } else {
          targetVpRef.current.x += dx / scale;
          targetVpRef.current.y += dy / scale;
        }
        zoomCenterRef.current = null;
        scheduleCameraFrame();
      }
    },
    [isDragging, isHoldingSpace, maximizedCellId, scheduleCameraFrame, viewMode, zoomBy],
  );

  useEffect(() => {
    const el = wrapperRef.current;
    if (!el) return;
    el.addEventListener("wheel", handleWheel, { passive: false });

    // Two-finger pinch zoom & pan on touch devices.
    let pinchPrev: { dist: number; midX: number; midY: number } | null = null;
    const onTouchStart = (e: TouchEvent) => {
      if (viewMode === "tiling" || maximizedCellId) return;
      if (e.touches.length === 2) {
        const [a, b] = [e.touches[0], e.touches[1]];
        pinchPrev = {
          dist: Math.hypot(b.clientX - a.clientX, b.clientY - a.clientY),
          midX: (a.clientX + b.clientX) / 2,
          midY: (a.clientY + b.clientY) / 2,
        };
      } else {
        pinchPrev = null;
      }
    };
    const onTouchMove = (e: TouchEvent) => {
      if (!pinchPrev || e.touches.length !== 2 || viewMode === "tiling" || maximizedCellId) return;
      e.preventDefault();
      const [a, b] = [e.touches[0], e.touches[1]];
      const dist = Math.hypot(b.clientX - a.clientX, b.clientY - a.clientY);
      const midX = (a.clientX + b.clientX) / 2;
      const midY = (a.clientY + b.clientY) / 2;
      const dx = midX - pinchPrev.midX;
      const dy = midY - pinchPrev.midY;
      if (dx || dy) {
        const cur = targetVpRef.current;
        const scale = Math.pow(2, cur.zoom);
        targetVpRef.current = { ...cur, x: cur.x - dx / scale, y: cur.y - dy / scale };
        scheduleCameraFrame();
      }
      if (pinchPrev.dist > 8 && dist > 8) {
        const deltaZoom = Math.log2(dist / pinchPrev.dist);
        if (Math.abs(deltaZoom) > 0.002) {
          zoomBy(deltaZoom, { x: midX, y: midY });
        }
      }
      pinchPrev = { dist, midX, midY };
    };
    const onTouchEnd = (e: TouchEvent) => {
      if (e.touches.length < 2) pinchPrev = null;
    };

    el.addEventListener("touchstart", onTouchStart, { passive: true });
    el.addEventListener("touchmove", onTouchMove, { passive: false });
    el.addEventListener("touchend", onTouchEnd, { passive: true });
    el.addEventListener("touchcancel", onTouchEnd, { passive: true });
    return () => {
      el.removeEventListener("wheel", handleWheel);
      el.removeEventListener("touchstart", onTouchStart);
      el.removeEventListener("touchmove", onTouchMove);
      el.removeEventListener("touchend", onTouchEnd);
      el.removeEventListener("touchcancel", onTouchEnd);
    };
  }, [handleWheel, maximizedCellId, scheduleCameraFrame, viewMode, zoomBy]);

  // Global keyboard shortcuts (Space pan, Undo/Redo, Ctrl+A/S/D, Delete, Arrow nudge)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const wrapper = wrapperRef.current;
      if (!wrapper) return;
      if (wrapper.closest("[hidden], [inert], [aria-hidden='true']")) return;
      const focusedInside =
        document.activeElement === wrapper ||
        (document.activeElement instanceof Node && wrapper.contains(document.activeElement));
      const hoveredWrapper = pointerInsideRef.current || wrapper.matches(":hover");
      const activeInCanvas = focusedInside || hoveredWrapper;
      const editableActive = isEditableTarget(e.target) || isEditableTarget(document.activeElement);
      const mod = e.ctrlKey || e.metaKey;
      const keyLower = e.key.toLowerCase();
      const isFitAllKey = mod && !e.shiftKey && !e.altKey && (e.code === "KeyA" || keyLower === "a");
      const isFocusCellKey = mod && !e.shiftKey && !e.altKey && (e.code === "KeyS" || keyLower === "s");
      const isMaximizeKey = mod && !e.shiftKey && !e.altKey && (e.code === "KeyD" || keyLower === "d");

      const getHoveredCellId = (): string | null => {
        const matches = Array.from(
          wrapper.querySelectorAll<HTMLElement>(".wiki-canvas-node:hover, .wiki-tiling-pane:hover"),
        );
        if (matches.length > 0) {
          const nonGroup = [...matches].reverse().find((el) => el.dataset.cellKind !== "group");
          const picked = nonGroup ?? matches[matches.length - 1];
          return picked?.dataset.cellId ?? null;
        }
        return wrapper.matches(":hover") ? null : hoveredCellIdRef.current;
      };
      const targetCellId =
        e.target instanceof Element
          ? (e.target.closest<HTMLElement>("[data-cell-id]")?.dataset.cellId ?? null)
          : null;
      // While editing a maximized Markdown/Note cell, the editor owns most keys,
      // but Ctrl/Cmd+D must still restore the cell instead of reaching the
      // browser's bookmark shortcut. Match only the editor of the editing cell
      // so external inputs are never hijacked.
      const targetEditorCellId =
        e.target instanceof Element
          ? (e.target.closest<HTMLElement>(".wiki-md-editor")?.closest<HTMLElement>("[data-cell-id]")
              ?.dataset.cellId ?? null)
          : null;
      const editingMaximizedMarkdown = Boolean(
        editingCellId &&
          maximizedCellId === editingCellId &&
          targetEditorCellId === editingCellId &&
          visibleCells.some(
            (c) => c.id === editingCellId && (c.kind === "md" || c.kind === "note"),
          ),
      );

      if (e.key === "Escape" && maximizedCellId && !editingCellId && !editableActive) {
        e.preventDefault();
        exitMaximize();
        return;
      }

      const editingDrawing = Boolean(
        editingCellId && visibleCells.some((c) => c.id === editingCellId && c.kind === "excalidraw"),
      );

      if (
        isMaximizeKey &&
        !e.repeat &&
        maximizedCellId &&
        !editingDrawing &&
        (editingMaximizedMarkdown ||
          (!editableActive &&
            (activeInCanvas || document.activeElement === document.body || !document.activeElement)))
      ) {
        e.preventDefault();
        exitMaximize();
        return;
      }

      // A maximized cell takes canvas focus itself, so Ctrl/Cmd+Enter always edits it.
      if (
        e.key === "Enter" &&
        mod &&
        !e.shiftKey &&
        !e.altKey &&
        !e.repeat &&
        maximizedCellId &&
        viewMode === "canvas" &&
        !editingCellId &&
        !editableActive &&
        !readonly &&
        activeInCanvas
      ) {
        const maximizedTarget = visibleCells.find((c) => c.id === maximizedCellId);
        if (maximizedTarget) {
          e.preventDefault();
          startEditCell(maximizedTarget.id);
          return;
        }
      }

      if (
        isMaximizeKey &&
        !e.repeat &&
        !maximizedCellId &&
        !editingEdgeId &&
        !editableActive &&
        activeInCanvas
      ) {
        const hoveredId = getHoveredCellId();
        const hoveredTarget = hoveredId ? visibleCells.find((c) => c.id === hoveredId && c.kind !== "group") : null;
        const fallbackId = targetCellId ?? (selectedIds.size === 1 ? Array.from(selectedIds)[0] : editingCellId);
        const target =
          hoveredTarget ??
          (fallbackId ? visibleCells.find((c) => c.id === fallbackId && c.kind !== "group") : null);
        if (target) {
          e.preventDefault();
          enterMaximize(target.id);
          return;
        }
      }

      if (
        (isFitAllKey || isFocusCellKey) &&
        !e.repeat &&
        viewMode === "canvas" &&
        !maximizedCellId &&
        !editingEdgeId &&
        !editableActive &&
        activeInCanvas
      ) {
        if (isFitAllKey) {
          e.preventDefault();
          if (!focusedInside) wrapper.focus({ preventScroll: true });
          zoomToFitAll();
          return;
        }
        const hoveredId = getHoveredCellId();
        if (hoveredId && !(selectedIds.size > 1 && selectedIds.has(hoveredId))) {
          const hoveredRect = nodeRects.get(hoveredId);
          if (hoveredRect) {
            e.preventDefault();
            if (!focusedInside) wrapper.focus({ preventScroll: true });
            setSelectedIds(new Set([hoveredId]));
            setSelectedEdgeId(null);
            zoomToBBox(rectToBBox(hoveredRect));
            return;
          }
        }
        if (selectedIds.size > 0) {
          e.preventDefault();
          if (!focusedInside) wrapper.focus({ preventScroll: true });
          zoomToSelection();
          return;
        }
        if (targetCellId) {
          const targetRect = nodeRects.get(targetCellId);
          if (targetRect) {
            e.preventDefault();
            if (!focusedInside) wrapper.focus({ preventScroll: true });
            setSelectedIds(new Set([targetCellId]));
            setSelectedEdgeId(null);
            zoomToBBox(rectToBBox(targetRect));
            return;
          }
        }
      }

      if (e.key === " " && !e.repeat && focusedInside && viewMode === "canvas" && !maximizedCellId && !editingCellId && !editingEdgeId && !editableActive) {
        e.preventDefault();
        setIsHoldingSpace(true);
        return;
      }

      // Ctrl/Cmd+Enter on the focused tile enters its edit mode, like double-click.
      if (
        e.key === "Enter" &&
        mod &&
        !e.shiftKey &&
        !e.altKey &&
        !e.repeat &&
        viewMode === "tiling" &&
        focusedTileCellId &&
        !readonly
      ) {
        const tileCell = visibleCells.find((c) => c.id === focusedTileCellId);
        if (tileCell) {
          e.preventDefault();
          startEditCell(tileCell.id);
          return;
        }
      }

      if (!focusedInside || maximizedCellId || editingCellId || editingEdgeId || editableActive) return;

      if (
        e.key === "Enter" &&
        mod &&
        !e.shiftKey &&
        !e.altKey &&
        !e.repeat &&
        selectedIds.size === 1 &&
        !readonly
      ) {
        const focusedId = Array.from(selectedIds)[0];
        const focusedCell = visibleCells.find((c) => c.id === focusedId);
        if (focusedCell) {
          e.preventDefault();
          startEditCell(focusedCell.id);
          return;
        }
      }

      if (!mod && !e.altKey && !e.shiftKey && keyLower === "t") {
        e.preventDefault();
        setViewMode((prev) => (prev === "canvas" ? "tiling" : "canvas"));
        return;
      }
      if (viewMode === "tiling") return;
      if (mod && keyLower === "z" && !e.shiftKey) {
        e.preventDefault();
        handleUndo();
      } else if (mod && ((keyLower === "z" && e.shiftKey) || keyLower === "y")) {
        e.preventDefault();
        handleRedo();
      } else if (mod && e.shiftKey && !e.altKey && keyLower === "a") {
        e.preventDefault();
        setSelectedIds(new Set(visibleCells.map((c) => c.id).filter(Boolean)));
        setSelectedEdgeId(null);
      } else if (e.key === "Escape") {
        setSelectedIds(new Set());
        setSelectedEdgeId(null);
        setConnectionDropMenu(null);
        wrapper.focus({ preventScroll: true });
      } else if ((e.key === "Backspace" || e.key === "Delete") && !readonly) {
        e.preventDefault();
        deleteSelection();
      } else if (
        ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.key) &&
        !readonly &&
        selectedIds.size > 0
      ) {
        e.preventDefault();
        const step = gridSpacingForZoom(vpRef.current.zoom) * (e.shiftKey ? 5 : 1);
        const dx = e.key === "ArrowLeft" ? -step : e.key === "ArrowRight" ? step : 0;
        const dy = e.key === "ArrowUp" ? -step : e.key === "ArrowDown" ? step : 0;
        const updates = new Map<string, Partial<CellLayout>>();
        selectedIds.forEach((id) => {
          const r = nodeRects.get(id);
          if (r) updates.set(id, { x: Math.round(r.x + dx), y: Math.round(r.y + dy) });
        });
        applyLocalLayouts(updates, true, true);
      }
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === " ") setIsHoldingSpace(false);
    };

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [
    applyLocalLayouts,
    deleteSelection,
    editingCellId,
    editingEdgeId,
    enterMaximize,
    exitMaximize,
    handleRedo,
    handleUndo,
    maximizedCellId,
    nodeRects,
    readonly,
    selectedIds,
    viewMode,
    visibleCells,
    zoomToBBox,
    zoomToFitAll,
    zoomToSelection,
  ]);

  // Synchronously block native browser text-selection, HTML5 drag, and iframe
  // pointer-capture while a canvas or node drag gesture is pending or active.
  // Critical when pressing down on an unselected cell with an iframe (e.g. Demo /
  // Agent with embedded Demo): selecting it immediately unmounts the content
  // blocker, so without `data-drag-pending` the iframe would swallow `pointerup`
  // and leave the drag listener stuck on `window`.
  const beginDragSelectionGuard = useCallback(() => {
    const wrapper = wrapperRef.current;
    wrapper?.setAttribute("data-drag-pending", "true");
    const prevent = (ev: Event) => ev.preventDefault();
    document.addEventListener("selectstart", prevent, true);
    document.addEventListener("dragstart", prevent, true);
    return () => {
      wrapper?.removeAttribute("data-drag-pending");
      document.removeEventListener("selectstart", prevent, true);
      document.removeEventListener("dragstart", prevent, true);
    };
  }, []);

  // Pan canvas via pointer drag
  const startPanDrag = useCallback(
    (startEvent: ReactPointerEvent) => {
      startEvent.preventDefault();
      const releaseSelectionGuard = beginDragSelectionGuard();
      setIsDragging(true);
      const startClient = { x: startEvent.clientX, y: startEvent.clientY };
      const startVp = { ...vpRef.current };
      const scale = Math.pow(2, startVp.zoom);
      let ended = false;

      const onUp = () => {
        if (ended) return;
        ended = true;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        window.removeEventListener("blur", onUp);
        releaseSelectionGuard();
        setIsDragging(false);
        saveViewport(entry.id, vpRef.current);
      };
      const onMove = (e: PointerEvent) => {
        if (e.pointerType === "mouse" && e.buttons === 0) {
          onUp();
          return;
        }
        const dx = (e.clientX - startClient.x) / scale;
        const dy = (e.clientY - startClient.y) / scale;
        const next = { x: startVp.x - dx, y: startVp.y - dy, zoom: startVp.zoom };
        vpRef.current = next;
        targetVpRef.current = { ...next };
        setViewport(next);
      };
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
      window.addEventListener("blur", onUp);
    },
    [beginDragSelectionGuard, entry.id],
  );

  // Empty canvas pointerdown: pan (middle/right/Space) or marquee select (left)
  const handleCanvasPointerDown = useCallback(
    (e: ReactPointerEvent<HTMLDivElement>) => {
      // Ignore React Portal events whose DOM target lives outside the canvas wrapper
      // (e.g., dialogs, popovers, dropdown menus spawned by interactive cell components).
      if (e.target instanceof Node && !e.currentTarget.contains(e.target)) {
        return;
      }
      const targetEl = e.target instanceof Element ? e.target : null;
      if (targetEl?.closest("[data-canvas-interactive='true']")) {
        return;
      }
      if (maximizedCellId) {
        exitMaximize();
        return;
      }

      wrapperRef.current?.focus({ preventScroll: true });
      setConnectionDropMenu(null);
      if (editingEdgeId) setEditingEdgeId(null);

      if (e.button === 1 || e.button === 2 || (e.button === 0 && isHoldingSpace)) {
        startPanDrag(e);
        return;
      }
      if (e.pointerType === "touch") {
        setSelectedIds(new Set());
        setSelectedEdgeId(null);
        startPanDrag(e);
        return;
      }
      if (e.button !== 0) return;

      const releaseSelectionGuard = beginDragSelectionGuard();
      const shift = e.shiftKey;
      const baseSelection = new Set(selectedIds);
      if (!shift) {
        setSelectedIds(new Set());
        setSelectedEdgeId(null);
      }

      const startWorld = screenToWorld(e.clientX, e.clientY);
      let moved = false;
      let ended = false;

      const onUp = () => {
        if (ended) return;
        ended = true;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        window.removeEventListener("blur", onUp);
        releaseSelectionGuard();
        setMarquee(null);
        setIsDragging(false);
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.buttons === 0) {
          onUp();
          return;
        }
        const curWorld = screenToWorld(ev.clientX, ev.clientY);
        if (!moved && Math.hypot(ev.clientX - e.clientX, ev.clientY - e.clientY) < 4) return;
        if (!moved) {
          moved = true;
          window.getSelection()?.removeAllRanges();
          setIsDragging(true);
        }
        const box: BBox = {
          minX: Math.min(startWorld.x, curWorld.x),
          minY: Math.min(startWorld.y, curWorld.y),
          maxX: Math.max(startWorld.x, curWorld.x),
          maxY: Math.max(startWorld.y, curWorld.y),
        };
        setMarquee(box);
        const nextSel = shift ? new Set(baseSelection) : new Set<string>();
        for (const cell of visibleCells) {
          const r = nodeRects.get(cell.id);
          if (!r) continue;
          const cBox = rectToBBox(r);
          const hit = cell.kind === "group" ? bboxContains(box, cBox) : bboxIntersects(box, cBox);
          if (hit) {
            if (shift && baseSelection.has(cell.id)) nextSel.delete(cell.id);
            else nextSel.add(cell.id);
          }
        }
        setSelectedIds(nextSel);
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
      window.addEventListener("blur", onUp);
    },
    [beginDragSelectionGuard, editingEdgeId, exitMaximize, isHoldingSpace, maximizedCellId, nodeRects, screenToWorld, selectedIds, startPanDrag, visibleCells],
  );

  // Double click on empty canvas creates a quick annotation card right under the cursor
  const handleCanvasDoubleClick = useCallback(
    (e: React.MouseEvent<HTMLDivElement>) => {
      if (readonly || maximizedCellId || e.target !== e.currentTarget) return;
      const world = screenToWorld(e.clientX, e.clientY);
      const def = defaultNodeDimensions("note");
      void createCellAt("note", { x: world.x - def.width / 2, y: world.y - def.height / 2 }, { openEditor: true });
    },
    [createCellAt, maximizedCellId, readonly, screenToWorld],
  );

  // Node drag (only invoked from explicit sibling shell handles — label, unselected
  // content shield, collapsed bar, or group surface — never from inside CanvasCellBoundary)
  const handleNodePointerDown = useCallback(
    (e: ReactPointerEvent, cell: WikiCell) => {
      if (maximizedCellId === cell.id) {
        e.stopPropagation();
        return;
      }
      if (e.target instanceof Node && !e.currentTarget.contains(e.target)) {
        e.stopPropagation();
        return;
      }
      if (e.button === 1 || e.button === 2 || (e.button === 0 && isHoldingSpace)) {
        e.stopPropagation();
        startPanDrag(e);
        return;
      }
      if (editingCellId === cell.id || e.button !== 0 || readonly) {
        e.stopPropagation();
        return;
      }

      e.stopPropagation();
      wrapperRef.current?.focus({ preventScroll: true });
      setConnectionDropMenu(null);
      setSelectedEdgeId(null);
      setEditingEdgeId(null);

      let activeSelection = selectedIds;
      if (e.shiftKey) {
        window.getSelection()?.removeAllRanges();
        const next = new Set(selectedIds);
        if (next.has(cell.id)) next.delete(cell.id);
        else next.add(cell.id);
        setSelectedIds(next);
        return;
      }

      const releaseSelectionGuard = beginDragSelectionGuard();
      window.getSelection()?.removeAllRanges();
      if (!selectedIds.has(cell.id)) {
        activeSelection = new Set([cell.id]);
        setSelectedIds(activeSelection);
      }

      // Collect all moving nodes (including cells geometrically contained inside any selected group!)
      const movingIds = new Set<string>(activeSelection);
      for (const id of Array.from(activeSelection)) {
        const c = visibleCells.find((item) => item.id === id);
        if (c?.kind === "group") {
          const gRect = nodeRects.get(id);
          if (!gRect) continue;
          const gBox = rectToBBox(gRect);
          for (const other of visibleCells) {
            if (other.id === id) continue;
            const oRect = nodeRects.get(other.id);
            if (oRect && bboxContains(gBox, rectToBBox(oRect))) {
              movingIds.add(other.id);
            }
          }
        }
      }

      const startRects = new Map<string, Rect>();
      movingIds.forEach((id) => {
        const r = nodeRects.get(id);
        if (r) startRects.set(id, { ...r });
      });

      const targetBoxes: BBox[] = [];
      for (const other of visibleCells) {
        if (movingIds.has(other.id) || other.kind === "group") continue;
        const r = nodeRects.get(other.id);
        if (r) targetBoxes.push(rectToBBox(r));
      }

      const startWorld = screenToWorld(e.clientX, e.clientY);
      const maxZ = visibleCells.reduce((acc, c) => Math.max(acc, c.layout?.z_index ?? 0), 0);
      let moved = false;
      let ended = false;
      let lastUpdates = new Map<string, Partial<CellLayout>>();

      const onUp = () => {
        if (ended) return;
        ended = true;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        window.removeEventListener("blur", onUp);
        releaseSelectionGuard();
        setSnapGuides([]);
        setIsDragging(false);
        setDraggingNodeIds(new Set());
        if (moved && lastUpdates.size > 0) {
          applyLocalLayouts(lastUpdates, true, true);
        }
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.buttons === 0) {
          onUp();
          return;
        }
        if (!moved && Math.hypot(ev.clientX - e.clientX, ev.clientY - e.clientY) < 4) return;
        if (!moved) {
          moved = true;
          window.getSelection()?.removeAllRanges();
          setIsDragging(true);
          setDraggingNodeIds(movingIds);
        }
        const curWorld = screenToWorld(ev.clientX, ev.clientY);
        let dx = curWorld.x - startWorld.x;
        let dy = curWorld.y - startWorld.y;
        if (ev.shiftKey) {
          if (Math.abs(dx) > Math.abs(dy)) dy = 0;
          else dx = 0;
        }

        const disableSnap = ev.altKey;
        const movingBoxes: BBox[] = [];
        startRects.forEach((r) => {
          movingBoxes.push(rectToBBox({ ...r, x: r.x + dx, y: r.y + dy }));
        });

        if (!disableSnap && (snapToObjects || snapToGrid)) {
          const scale = Math.pow(2, vpRef.current.zoom);
          const snap = computeSnapping({
            moving: movingBoxes,
            targets: targetBoxes,
            snapToObjects,
            snapToGrid,
            gridSpacing: gridSpacingForZoom(vpRef.current.zoom),
            threshold: OBJECT_SNAP_DISTANCE / scale,
          });
          dx += snap.dx;
          dy += snap.dy;
          setSnapGuides(snap.guides);
        } else {
          setSnapGuides([]);
        }

        const updates = new Map<string, Partial<CellLayout>>();
        let zOffset = 1;
        startRects.forEach((r, id) => {
          updates.set(id, {
            x: Math.round(r.x + dx),
            y: Math.round(r.y + dy),
            z_index: maxZ + zOffset++,
          });
        });
        lastUpdates = updates;
        applyLocalLayouts(updates, false, false);
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
      window.addEventListener("blur", onUp);
    },
    [
      applyLocalLayouts,
      beginDragSelectionGuard,
      editingCellId,
      isHoldingSpace,
      maximizedCellId,
      nodeRects,
      readonly,
      screenToWorld,
      selectedIds,
      snapToGrid,
      snapToObjects,
      startPanDrag,
      visibleCells,
    ],
  );

  // Node resize via 8 handles
  const handleResizePointerDown = useCallback(
    (e: ReactPointerEvent, cell: WikiCell, handle: ResizeHandle) => {
      if (e.button !== 0 || readonly) return;
      e.stopPropagation();
      e.preventDefault();

      const startRect = nodeRects.get(cell.id);
      if (!startRect) return;
      const releaseSelectionGuard = beginDragSelectionGuard();
      const startBox = rectToBBox(startRect);
      setSelectedIds(new Set([cell.id]));
      setSelectedEdgeId(null);
      setIsDragging(true);

      const resizeX = handle.includes("left") || handle.includes("right");
      const resizeY = handle.includes("top") || handle.includes("bottom");
      let lastPatch: Partial<CellLayout> | null = null;
      let ended = false;

      const onUp = () => {
        if (ended) return;
        ended = true;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        window.removeEventListener("blur", onUp);
        releaseSelectionGuard();
        setIsDragging(false);
        if (lastPatch) {
          applyLocalLayouts(new Map([[cell.id, lastPatch]]), true, true);
        }
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.buttons === 0) {
          onUp();
          return;
        }
        const pt = screenToWorld(ev.clientX, ev.clientY);
        const grid = gridSpacingForZoom(vpRef.current.zoom);
        const snapPt = !ev.altKey && snapToGrid
          ? { x: Math.round(pt.x / grid) * grid, y: Math.round(pt.y / grid) * grid }
          : pt;

        let minX = startBox.minX;
        let minY = startBox.minY;
        let maxX = startBox.maxX;
        let maxY = startBox.maxY;

        if (handle.includes("left")) minX = Math.min(maxX - MIN_NODE_WIDTH, snapPt.x);
        if (handle.includes("right")) maxX = Math.max(minX + MIN_NODE_WIDTH, snapPt.x);
        if (handle.includes("top")) minY = Math.min(maxY - MIN_NODE_HEIGHT, snapPt.y);
        if (handle.includes("bottom")) maxY = Math.max(minY + MIN_NODE_HEIGHT, snapPt.y);

        const patch: Partial<CellLayout> = {
          x: Math.round(minX),
          y: Math.round(minY),
          width: Math.round(maxX - minX),
          ...(resizeY ? { height: Math.round(maxY - minY) } : {}),
        };
        if (!resizeX) delete patch.width;
        lastPatch = patch;
        applyLocalLayouts(new Map([[cell.id, patch]]), false, false);
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
      window.addEventListener("blur", onUp);
    },
    [applyLocalLayouts, beginDragSelectionGuard, nodeRects, readonly, screenToWorld, snapToGrid],
  );

  // Double-click bottom resize edge resets card height back to auto-fit content
  const handleResizeDoubleClick = useCallback(
    (e: React.MouseEvent, cell: WikiCell, handle: ResizeHandle) => {
      if (readonly || handle !== "bottom" || cell.kind === "group") return;
      e.stopPropagation();
      applyLocalLayouts(new Map([[cell.id, { height: null }]]), true, true);
    },
    [applyLocalLayouts, readonly],
  );

  // Drag connection port to connect to another cell or drop on empty space to create a card
  const handleConnectionPointerDown = useCallback(
    (e: ReactPointerEvent, cell: WikiCell, side: ConcreteSide) => {
      if (e.button !== 0 || readonly) return;
      e.stopPropagation();
      e.preventDefault();
      const releaseSelectionGuard = beginDragSelectionGuard();
      setSelectedIds(new Set());
      setSelectedEdgeId(null);
      setConnectionDropMenu(null);
      setIsDragging(true);

      const candidates = visibleCells
        .filter((c) => c.id && c.id !== cell.id)
        .map((c) => {
          const r = nodeRects.get(c.id);
          return r ? { id: c.id, box: rectToBBox(r) } : null;
        })
        .filter((item): item is { id: string; box: BBox } => item !== null);

      const scale = Math.pow(2, vpRef.current.zoom);
      const snapThreshold = Math.max(24, 34 / scale);

      let latestTarget: { cellId: string; side: ConcreteSide } | null = null;
      let ended = false;

      const cleanup = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        window.removeEventListener("blur", onCancel);
        releaseSelectionGuard();
        setIsDragging(false);
        setDraggingConn(null);
      };

      const onCancel = () => {
        if (ended) return;
        ended = true;
        cleanup();
      };

      const onUp = (ev: PointerEvent) => {
        if (ended) return;
        ended = true;
        cleanup();

        if (latestTarget) {
          const newEdge: CanvasEdge = {
            id: crypto.randomUUID(),
            from_cell_id: cell.id,
            from_side: side,
            from_end: "none",
            to_cell_id: latestTarget.cellId,
            to_side: latestTarget.side,
            to_end: "arrow",
            label: "",
            color: "",
            style: "bezier",
          };
          upsertEdge(newEdge);
          setSelectedEdgeId(newEdge.id);
        } else if (Math.hypot(ev.clientX - e.clientX, ev.clientY - e.clientY) > 16) {
          const wrapperRect = wrapperRef.current?.getBoundingClientRect();
          const worldPos = screenToWorld(ev.clientX, ev.clientY);
          const screenPos = {
            x: ev.clientX - (wrapperRect?.left ?? 0),
            y: ev.clientY - (wrapperRect?.top ?? 0),
          };
          setConnectionDropMenu({ fromCellId: cell.id, fromSide: side, worldPos, screenPos });
        }
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.buttons === 0) {
          onCancel();
          return;
        }
        const pt = screenToWorld(ev.clientX, ev.clientY);
        latestTarget = findSnapPort(pt, candidates, cell.id, snapThreshold);
        setDraggingConn({
          fromCellId: cell.id,
          fromSide: side,
          pointer: pt,
          snapTarget: latestTarget,
        });
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
      window.addEventListener("blur", onCancel);
    },
    [beginDragSelectionGuard, nodeRects, readonly, screenToWorld, upsertEdge, visibleCells],
  );

  // Drag new cell from bottom dock onto canvas
  const handleDockDragStart = useCallback(
    (e: ReactPointerEvent, kind: string) => {
      if (readonly) return;
      const releaseSelectionGuard = beginDragSelectionGuard();
      const def = defaultNodeDimensions(kind);
      let draggingGhost = false;
      let ended = false;
      let latestRect: Rect | null = null;

      const onUp = () => {
        if (ended) return;
        ended = true;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        window.removeEventListener("blur", onUp);
        releaseSelectionGuard();
        setIsDragging(false);
        setGhostNode(null);
        if (draggingGhost && latestRect) {
          void createCellAt(kind, { x: latestRect.x, y: latestRect.y }, { openEditor: true });
        }
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.buttons === 0) {
          onUp();
          return;
        }
        if (!draggingGhost && Math.hypot(ev.clientX - e.clientX, ev.clientY - e.clientY) < 8) return;
        draggingGhost = true;
        setIsDragging(true);
        const world = screenToWorld(ev.clientX, ev.clientY);
        const grid = gridSpacingForZoom(vpRef.current.zoom);
        const rawX = world.x - def.width / 2;
        const rawY = world.y - def.height / 2;
        const x = snapToGrid ? Math.round(rawX / grid) * grid : Math.round(rawX);
        const y = snapToGrid ? Math.round(rawY / grid) * grid : Math.round(rawY);
        latestRect = { x, y, width: def.width, height: def.height };
        setGhostNode({ kind, rect: latestRect });
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
      window.addEventListener("blur", onUp);
    },
    [beginDragSelectionGuard, createCellAt, readonly, screenToWorld, snapToGrid],
  );

  // Add cell at viewport center on dock button click
  const handleDockAddClick = useCallback(
    (kind: string) => {
      if (readonly) return;
      const def = defaultNodeDimensions(kind);
      const vp = vpRef.current;
      void createCellAt(
        kind,
        { x: Math.round(vp.x - def.width / 2), y: Math.round(vp.y - def.height / 2) },
        { openEditor: true },
      );
    },
    [createCellAt, readonly],
  );

  // Floating menu anchor calculation
  const selectedCellsList = useMemo(
    () => visibleCells.filter((c) => selectedIds.has(c.id)),
    [visibleCells, selectedIds],
  );
  const selectedEdge = useMemo(
    () => (selectedEdgeId ? edges.find((e) => e.id === selectedEdgeId) ?? null : null),
    [edges, selectedEdgeId],
  );

  const maximizedCell = useMemo(
    () => (maximizedCellId ? visibleCells.find((c) => c.id === maximizedCellId) ?? null : null),
    [maximizedCellId, visibleCells],
  );

  const maximizedNodeRect = useMemo<Rect | null>(() => {
    if (!maximizedCell || viewMode !== "canvas") return null;
    const anchor =
      maximizeAnchorRef.current && maximizeAnchorRef.current.cellId === maximizedCell.id
        ? maximizeAnchorRef.current
        : null;
    const baseRect = nodeRects.get(maximizedCell.id);
    const cx = anchor?.cx ?? (baseRect ? baseRect.x + baseRect.width / 2 : vpRef.current.x);
    const cy = anchor?.cy ?? (baseRect ? baseRect.y + baseRect.height / 2 : vpRef.current.y);
    const maxW = Math.max(MIN_NODE_WIDTH, Math.round(wrapperSize.width - MAXIMIZE_GAP * 2));
    const maxH = Math.max(MIN_NODE_HEIGHT, Math.round(wrapperSize.height - MAXIMIZE_TOP_GAP - MAXIMIZE_GAP));
    return {
      x: cx - maxW / 2,
      y: cy - wrapperSize.height / 2 + MAXIMIZE_TOP_GAP,
      width: maxW,
      height: maxH,
    };
  }, [maximizedCell, nodeRects, viewMode, wrapperSize.height, wrapperSize.width]);

  const maxNodeZ = useMemo(
    () => visibleCells.reduce((acc, c, idx) => Math.max(acc, c.layout?.z_index ?? idx + 1), 0),
    [visibleCells],
  );
  const backdropZ = Math.max(9000, maxNodeZ + 10);
  const maximizedZ = Math.max(9500, maxNodeZ + 20);

  const floatingMenuAnchor = useMemo<Point | null>(() => {
    if (isDragging || editingCellId || editingEdgeId || maximizedCell) return null;
    if (selectedEdge) {
      const fr = nodeRects.get(selectedEdge.from_cell_id);
      const tr = nodeRects.get(selectedEdge.to_cell_id);
      if (!fr || !tr) return null;
      const midWorld = { x: (fr.x + fr.width / 2 + tr.x + tr.width / 2) / 2, y: (fr.y + fr.height / 2 + tr.y + tr.height / 2) / 2 };
      const local = worldToScreenLocal(midWorld);
      return {
        x: clamp(local.x, 120, Math.max(120, wrapperSize.width - 120)),
        y: clamp(local.y - 44, 16, Math.max(16, wrapperSize.height - 64)),
      };
    }
    if (selectedCellsList.length === 0) return null;
    const union = unionBBoxes(
      selectedCellsList
        .map((c) => nodeRects.get(c.id))
        .filter((r): r is Rect => Boolean(r))
        .map(rectToBBox),
    );
    if (!union) return null;
    const topCenter = worldToScreenLocal({ x: (union.minX + union.maxX) / 2, y: union.minY });
    return {
      x: clamp(topCenter.x, 150, Math.max(150, wrapperSize.width - 150)),
      y: clamp(topCenter.y - 48, 12, Math.max(12, wrapperSize.height - 64)),
    };
  }, [
    editingCellId,
    editingEdgeId,
    isDragging,
    maximizedCell,
    nodeRects,
    selectedCellsList,
    selectedEdge,
    worldToScreenLocal,
    wrapperSize.height,
    wrapperSize.width,
  ]);

  // Viewport culling with generous margin so scrolling feels seamless
  const scale = Math.pow(2, viewport.zoom);
  const zoomedOut = viewport.zoom <= ZOOM_BREAKPOINT;
  // Derived every frame so zoom-compensated UI (labels, LOD titles) scales smoothly during zoom animation.
  const zoomMultiplier = Math.sqrt(1 / Math.pow(2, viewport.zoom));
  const gridSpacing = gridSpacingForZoom(viewport.zoom);
  const patternSize = gridSpacing * scale;
  const patternOffsetX = wrapperSize.width / 2 - (viewport.x % gridSpacing) * scale;
  const patternOffsetY = wrapperSize.height / 2 - (viewport.y % gridSpacing) * scale;

  const viewportWorldBBox = useMemo<BBox>(() => {
    const halfW = wrapperSize.width / 2 / scale;
    const halfH = wrapperSize.height / 2 / scale;
    const margin = 320 / scale;
    return {
      minX: viewport.x - halfW - margin,
      minY: viewport.y - halfH - margin,
      maxX: viewport.x + halfW + margin,
      maxY: viewport.y + halfH + margin,
    };
  }, [scale, viewport.x, viewport.y, wrapperSize.height, wrapperSize.width]);

  // Agent, demo and drawing cells stay mounted whatever the viewport shows:
  // their content (a conversation, a sandbox, a rendered preview) is costly to rebuild.
  const renderedCells = useMemo(() => {
    return visibleCells.filter((cell, idx) => {
      const key = cellKey(cell, idx);
      if (isLiveCellKind(cell.kind) || editingCellId === cell.id || maximizedCellId === cell.id || selectedIds.has(cell.id)) {
        return true;
      }
      const r = nodeRects.get(key);
      if (!r) return true;
      return bboxIntersects(viewportWorldBBox, rectToBBox(r));
    });
  }, [editingCellId, maximizedCellId, nodeRects, selectedIds, viewportWorldBBox, visibleCells]);

  // Save quiz list (splitting multiple quizzes into adjacent cards on canvas)
  const saveQuizzes = useCallback(
    async (cellId: string, quizzes: Quiz[]): Promise<boolean> => {
      const [first, ...rest] = quizzes;
      const current = latestRef.current;
      if (!first || !current) return false;
      const anchor = nodeRects.get(cellId) ?? { x: 0, y: 0, width: 768, height: 280 };
      const nextCells: PutCellInput[] = current.cells.map((c) =>
        c.id === cellId ? outgoingCell({ ...c, body: first }) : outgoingCell(c),
      );
      rest.forEach((quiz, idx) => {
        nextCells.push({
          id: crypto.randomUUID(),
          kind: "quiz",
          body: quiz,
          stored: false,
          layout: {
            x: Math.round(anchor.x),
            y: Math.round(anchor.y + (anchor.height + 32) * (idx + 1)),
            width: anchor.width,
            height: null,
          },
        });
      });
      if (await writeCells(nextCells)) {
        closeEdit();
        return true;
      }
      return false;
    },
    [closeEdit, nodeRects, writeCells],
  );

  // Render body inside a CanvasNodeShell (or fullscreen overlay)
  const renderCellBody = (cell: WikiCell, editingHere: boolean, isFullscreen = false) => {
    const owned = attachmentOf(cell);
    const quiz = quizOf(cell);
    const agent = agentOf(cell);
    const acp = acpOf(cell);
    const demoTitle = owned?.filename.replace(/\.tsx$/i, "") || "交互演示";

    if (cell.kind === "group") return null;

    if (cell.kind === "plan") {
      return (
        <PlanCellContent
          cell={cell}
          editing={editingHere}
          saving={saving}
          onCancelEdit={closeEdit}
          save={(body) => updateCellBody(cell.id, body)}
          onOpenEntry={onOpenEntry}
          onMissingLink={onMissingLink}
        />
      );
    }
    if (cell.kind === "agent") {
      return (
        <AgentCell
          body={agent}
          editing={editingHere}
          saving={saving}
          fullscreen={isFullscreen}
          onStartEdit={() => startEditCell(cell.id)}
          onCancelEdit={closeEdit}
          onBind={(next) => updateCellBody(cell.id, next)}
        />
      );
    }
    if (cell.kind === "acp") {
      return (
        <AcpCell
          body={acp}
          editing={editingHere}
          saving={saving}
          fullscreen={isFullscreen}
          onStartEdit={() => startEditCell(cell.id)}
          onCancelEdit={closeEdit}
          onBind={(next) => updateCellBody(cell.id, next)}
        />
      );
    }
    if (cell.kind === "quiz") {
      if (editingHere) {
        return (
          <QuizCellEditor
            key={cell.id}
            initialQuiz={quiz}
            saving={saving}
            onCancel={closeEdit}
            onSave={(quizzes) => saveQuizzes(cell.id, quizzes)}
          />
        );
      }
      return quiz ? (
        <QuizView key={cell.id} quiz={quiz} />
      ) : (
        <p className="m-0 text-sm text-muted-foreground">空题目卡片，双击粘贴或编辑 MedQuiz JSON</p>
      );
    }
    if (cell.kind === "image") {
      if (editingHere) {
        return (
          <ImageCellEditor
            key={cell.id}
            entryId={entry.id}
            initialBody={owned}
            saving={saving}
            onCancel={closeEdit}
            onSave={async (body) => {
              const ok = await updateCellBody(cell.id, body);
              if (ok) closeEdit();
              return ok;
            }}
          />
        );
      }
      return owned ? (
        <ImageCellView body={owned} />
      ) : (
        <p className="m-0 text-sm text-muted-foreground">空图片卡片，双击选择、拖拽或粘贴图片</p>
      );
    }
    if (cell.kind === "demo") {
      if (editingHere) {
        return (
          <DemoCellEditor
            key={cell.id}
            entryId={entry.id}
            attachmentId={owned?.attachment_id}
            initialFilename={owned?.filename}
            saving={saving}
            onCancel={closeEdit}
            onSave={async (result) => {
              const attachmentId = result.attachment.attachment_id ?? result.attachment.id ?? "";
              const ok = await updateCellBody(cell.id, {
                entry_id: entry.id,
                attachment_id: attachmentId,
                filename: result.attachment.filename,
              });
              if (ok) closeEdit();
              return ok;
            }}
          />
        );
      }
      return owned ? (
        <DemoAttachment
          key={`${owned.entry_id}/${owned.attachment_id}`}
          reference={{ entryId: owned.entry_id, attachmentId: owned.attachment_id }}
          title={demoTitle}
          onEdit={() => startEditCell(cell.id)}
        />
      ) : (
        <p className="m-0 text-sm text-muted-foreground">空演示卡片，双击编写 TSX 演示源码</p>
      );
    }

    if (cell.kind === "excalidraw") {
      if (editingHere) {
        return (
          <Suspense>
            <ExcalidrawCellEditor
              key={cell.id}
              entryId={entry.id}
              attachmentId={owned?.attachment_id}
              initialFilename={owned?.filename}
              saving={saving}
              onCancel={closeEdit}
              onSave={async (result) => {
                const attachmentId = result.attachment.attachment_id ?? result.attachment.id ?? "";
                const ok = await updateCellBody(cell.id, {
                  entry_id: entry.id,
                  attachment_id: attachmentId,
                  filename: result.attachment.filename,
                });
                if (ok) closeEdit();
                return ok;
              }}
            />
          </Suspense>
        );
      }
      return owned ? (
        <Suspense>
          <ExcalidrawCellView
            key={`${owned.entry_id}/${owned.attachment_id}`}
            body={owned}
            onEdit={() => startEditCell(cell.id)}
          />
        </Suspense>
      ) : (
        <p className="m-0 text-sm text-muted-foreground" data-wiki-excalidraw-empty="">空绘图卡片，双击开始绘制</p>
      );
    }

    // `md` and `note` share the native CodeMirror 6 live-preview Markdown editor;
    // Save / Cancel actions hang in the unified top cell chrome bar.
    if (editingHere) {
      return (
        <div className={isFullscreen ? "flex min-h-0 flex-1 flex-col" : "flex min-h-48 flex-col"}>
          <WikiMarkdownEditor
            key={editSessionKeyRef.current}
            entryId={entry.id}
            cellId={cell.id}
            entryTitle={entry.title}
            initialContent={draft}
            getContent={() => draftRef.current}
            onChange={(text) => {
              if (!editOpenRef.current) return;
              setCellDraft(entry.id, text);
              setDraft(text);
            }}
            onUploadsChange={setUploading}
            onUploaded={(meta) => void handleEditorUploadedImage(meta)}
            onSaveNext={() => void commitTextEdit()}
            onExitMaximize={maximizedCellId === cell.id ? () => exitMaximize() : undefined}
            onOpenEntry={onOpenEntry}
            onMissingLink={onMissingLink}
          />
        </div>
      );
    }

    const markdown = String(cell.body ?? "");
    return markdown.trim() ? (
      <MarkdownBlock
        entry={entry}
        content={markdown}
        cacheKey={`${entry.id}:${cell.id}`}
        onOpenEntry={onOpenEntry}
        onMissingLink={onMissingLink}
      />
    ) : (
      <p className="m-0 text-sm text-muted-foreground">
        {cell.kind === "note" ? "空批注卡片，双击输入批注…" : "空 Markdown 卡片，双击编辑…"}
      </p>
    );
  };

  const textEditActions: CellEditActions = {
    saving,
    saveDisabled: saving || uploading || !draft.trim(),
    onCancel: closeEdit,
    onSave: () => void commitTextEdit(),
  };

  const getCellEditActions = (cell: WikiCell): CellEditActions | undefined =>
    editingCellId === cell.id && (cell.kind === "md" || cell.kind === "note")
      ? textEditActions
      : undefined;

  if (error) {
    return (
      <div className="flex flex-1 items-center justify-center p-6">
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      </div>
    );
  }

  return (
    <div
      ref={wrapperRef}
      tabIndex={-1}
      aria-label="词条画布容器"
      aria-busy={saving}
      data-maximized-cell-id={maximizedCell?.id ?? undefined}
      className={[
        "wiki-canvas-wrapper",
        isDragging ? "is-dragging" : "",
        isHoldingSpace ? "is-panning" : "",
        zoomedOut ? "mod-zoomed-out" : "",
        readonly ? "mod-readonly" : "",
        maximizedCell ? "has-maximized-node" : "",
      ]
        .filter(Boolean)
        .join(" ")}
      style={{ "--wiki-zoom-multiplier": String(zoomMultiplier) } as React.CSSProperties}
      onPointerEnter={() => {
        pointerInsideRef.current = true;
      }}
      onPointerMove={(e) => {
        pointerInsideRef.current = true;
        lastPointerRef.current = { x: e.clientX, y: e.clientY };
        const cellEl = e.target instanceof Element ? e.target.closest<HTMLElement>("[data-cell-id]") : null;
        hoveredCellIdRef.current = cellEl?.dataset.cellId ?? null;
      }}
      onPointerLeave={() => {
        pointerInsideRef.current = false;
        lastPointerRef.current = null;
        hoveredCellIdRef.current = null;
      }}
      onPointerDown={viewMode === "canvas" ? handleCanvasPointerDown : undefined}
      onDoubleClick={viewMode === "canvas" ? handleCanvasDoubleClick : undefined}
      onDragOver={(e) => {
        if (viewMode === "canvas" && !readonly && e.dataTransfer.types.includes("Files")) e.preventDefault();
      }}
      onDrop={(e) => {
        if (viewMode !== "canvas" || readonly || maximizedCellId || !e.dataTransfer.types.includes("Files")) return;
        const target = e.target instanceof Element ? e.target : null;
        if (e.defaultPrevented || target?.closest("[data-canvas-interactive='true'], .wiki-tiling-view")) return;
        const handled = handleCanvasImageFiles(Array.from(e.dataTransfer.files), { x: e.clientX, y: e.clientY });
        if (handled) e.preventDefault();
      }}
      onContextMenu={viewMode === "canvas" ? (e) => e.preventDefault() : undefined}
    >
      {viewMode === "tiling" ? (
        <CanvasTilingView
          tree={tileTree}
          cellsById={tileableCellsById}
          focusedCellId={focusedTileCellId}
          editingCellId={editingCellId}
          maximizedCellId={maximizedCell?.id ?? null}
          preset={tilingPreset}
          readonly={readonly}
          canStore={visibleCells.length > 1}
          canDelete={visibleCells.length > 1}
          onSelectCell={(cellId) => {
            setSelectedIds(new Set([cellId]));
            setSelectedEdgeId(null);
          }}
          onEditCell={startEditCell}
          onToggleMaximizeCell={toggleMaximize}
          onStoreCell={storeCell}
          onDeleteCell={deleteCellById}
          onSwitchToCanvas={() => {
            if (maximizedCellId) exitMaximize({ restoreViewport: false, focusWrapper: false });
            setViewMode("canvas");
          }}
          onChangePreset={handleChangeTilingPreset}
          onResizeSplit={handleResizeTileSplit}
          onToggleSplitDirection={handleToggleTileSplitDirection}
          onPromoteToMaster={handlePromoteTileToMaster}
          onEqualize={handleEqualizeTiles}
          onDockPane={handleDockTilePane}
          onAddCell={handleDockAddClick}
          renderCellBody={renderCellBody}
          getEditActions={getCellEditActions}
        />
      ) : (
        <>
          {/* Infinite 4-level LOD SVG dot-grid background */}
          <svg className="wiki-canvas-background" aria-hidden="true">
        <pattern
          id={patternId}
          patternUnits="userSpaceOnUse"
          x={patternOffsetX}
          y={patternOffsetY}
          width={patternSize}
          height={patternSize}
        >
          <circle cx="0.9" cy="0.9" r="0.9" />
        </pattern>
        <rect x="0" y="0" width="100%" height="100%" fill={`url(#${patternId})`} />
      </svg>

      {/* World-space CSS Transform stage */}
      <div
        className="wiki-canvas-stage"
        style={{
          transform: `translate(${wrapperSize.width / 2}px, ${wrapperSize.height / 2}px) scale(${scale}) translate(${-viewport.x}px, ${-viewport.y}px)`,
        }}
      >
        {/* Edges + Arrowheads + Midpoint inline annotations */}
        <CanvasEdgesLayer
          edges={edges}
          nodeRects={nodeRects}
          selectedEdgeId={selectedEdgeId}
          editingEdgeId={editingEdgeId}
          draggingConnection={draggingConn}
          readonly={readonly}
          onSelectEdge={(edgeId) => {
            setSelectedIds(new Set());
            setSelectedEdgeId(edgeId);
          }}
          onStartEditLabel={(edgeId) => {
            setSelectedIds(new Set());
            setSelectedEdgeId(edgeId);
            setEditingEdgeId(edgeId);
          }}
          onCommitLabel={(edgeId, label) => {
            setEditingEdgeId(null);
            const target = edges.find((e) => e.id === edgeId);
            if (!target || target.label === label.trim()) return;
            upsertEdge({ ...target, label: label.trim() });
          }}
          onCancelEditLabel={() => setEditingEdgeId(null)}
        />

        {/* Dimmed Hyprland-style backdrop behind the maximized node */}
        {maximizedCell && (
          <div
            className="wiki-canvas-maximize-backdrop"
            style={{
              transform: `translate(${viewport.x - (wrapperSize.width / 2 + 48) / scale}px, ${viewport.y - (wrapperSize.height / 2 + 48) / scale}px)`,
              width: `${(wrapperSize.width + 96) / scale}px`,
              height: `${(wrapperSize.height + 96) / scale}px`,
              zIndex: backdropZ,
            }}
            onPointerDown={(e) => {
              e.stopPropagation();
              exitMaximize();
            }}
            onClick={(e) => e.stopPropagation()}
            onDoubleClick={(e) => e.stopPropagation()}
          />
        )}

        {/* Visible & virtualized cell cards */}
        {renderedCells.map((cell, idx) => {
          const key = cellKey(cell, idx);
          const rect = nodeRects.get(key) ?? { x: 0, y: 0, width: 768, height: 220 };
          const selected = selectedIds.has(cell.id);
          const isMaximized = maximizedCell?.id === cell.id;
          const focused = (selectedIds.size === 1 && selected) || isMaximized;
          const editingHere = editingCellId === cell.id;
          return (
            <CanvasNodeShell
              key={key}
              cell={cell}
              rect={rect}
              zIndex={isMaximized ? maximizedZ : (cell.layout?.z_index ?? idx + 1)}
              selected={selected}
              focused={focused}
              editing={editingHere}
              maximized={isMaximized}
              maximizedRect={isMaximized ? maximizedNodeRect : null}
              dragging={draggingNodeIds.has(cell.id)}
              isPanning={isHoldingSpace}
              zoomedOut={zoomedOut}
              readonly={readonly}
              alwaysKeepLoaded={isLiveCellKind(cell.kind) || editingHere || isMaximized}
              onMeasuredHeight={handleMeasuredHeight}
              onPointerDownNode={handleNodePointerDown}
              onRequestPan={startPanDrag}
              onRequestEdit={(targetCell) => startEditCell(targetCell.id)}
              onResizePointerDown={handleResizePointerDown}
              onResizeDoubleClick={handleResizeDoubleClick}
              onConnectionPointerDown={handleConnectionPointerDown}
              onCommitGroupLabel={(targetCell, label) => {
                void updateCellBody(targetCell.id, { label });
                if (editingCellId === targetCell.id) closeEdit();
              }}
              onToggleMaximize={
                cell.kind === "group"
                  ? undefined
                  : (targetCell) => toggleMaximize(targetCell.id)
              }
              editActions={getCellEditActions(cell)}
            >
              {renderCellBody(cell, editingHere, isMaximized)}
            </CanvasNodeShell>
          );
        })}

        {/* Ghost preview when dragging a card from the bottom dock */}
        {ghostNode && (
          <div
            className="wiki-canvas-ghost"
            style={{
              transform: `translate(${ghostNode.rect.x}px, ${ghostNode.rect.y}px)`,
              width: `${ghostNode.rect.width}px`,
              height: `${ghostNode.rect.height}px`,
            }}
          >
            <KindIcon kind={ghostNode.kind} className="size-5 opacity-70" />
            <span className="text-xs font-medium">{cellKind(ghostNode.kind).label}</span>
          </div>
        )}

        {/* Snap alignment guides */}
        {snapGuides.length > 0 && (
          <svg className="wiki-canvas-snaps" aria-hidden="true">
            {snapGuides.map((g, i) => (
              <g key={i}>
                <line x1={g.x1} y1={g.y1} x2={g.x2} y2={g.y2} />
                {g.points.map((p, j) => (
                  <circle key={j} cx={p.x} cy={p.y} r={4} />
                ))}
              </g>
            ))}
          </svg>
        )}

        {/* Marquee selection rectangle */}
        {marquee && (
          <div
            className="wiki-canvas-marquee"
            style={{
              transform: `translate(${marquee.minX}px, ${marquee.minY}px)`,
              width: `${marquee.maxX - marquee.minX}px`,
              height: `${marquee.maxY - marquee.minY}px`,
            }}
          />
        )}
      </div>

      {/* Quick-create menu when dragging an edge into empty space */}
      {connectionDropMenu && (
        <div
          className="wiki-canvas-drop-menu"
          style={{
            left: `${clamp(connectionDropMenu.screenPos.x, 12, Math.max(12, wrapperSize.width - 180))}px`,
            top: `${clamp(connectionDropMenu.screenPos.y, 12, Math.max(12, wrapperSize.height - 200))}px`,
          }}
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => e.stopPropagation()}
        >
          <div className="px-2 py-1 text-[11px] font-medium text-muted-foreground">连接并新建卡片</div>
          {(["note", "md", "plan", "agent", "acp"] as const).map((kind) => (
            <button
              key={kind}
              type="button"
              className="wiki-canvas-popover-item"
              onClick={() => {
                const { fromCellId, fromSide, worldPos } = connectionDropMenu;
                const def = defaultNodeDimensions(kind);
                setConnectionDropMenu(null);
                void createCellAt(
                  kind,
                  { x: worldPos.x - (fromSide === "left" ? def.width : 0), y: worldPos.y - def.height / 2 },
                  { connectFrom: { cellId: fromCellId, side: fromSide }, openEditor: true },
                );
              }}
            >
              <KindIcon kind={kind} className="size-3.5" />
              <span>新建{cellKind(kind).label}</span>
            </button>
          ))}
        </div>
      )}

      {/* Floating selection toolbar for selected cells or edge */}
      {floatingMenuAnchor && !readonly && (
        <CanvasFloatingMenu
          anchor={floatingMenuAnchor}
          selectedCells={selectedCellsList}
          selectedEdge={selectedEdge}
          canStore={visibleCells.length > 1}
          canDelete={selectedEdge ? true : visibleCells.length > selectedCellsList.length}
          onEditCell={startEditCell}
          onToggleCollapse={(cellId) => {
            const target = visibleCells.find((c) => c.id === cellId);
            if (!target) return;
            applyLocalLayouts(new Map([[cellId, { collapsed: !target.layout?.collapsed }]]), true, true);
          }}
          onSetColor={(color) => {
            const updates = new Map<string, Partial<CellLayout>>();
            selectedCellsList.forEach((c) => updates.set(c.id, { color }));
            applyLocalLayouts(updates, true, true);
          }}
          onConvertNoteMd={handleConvertNoteMd}
          onStoreCell={storeCell}
          onDeleteSelection={deleteSelection}
          onGroupSelection={handleGroupSelection}
          onZoomToSelection={zoomToSelection}
          onMaximizeCell={(cellId) => enterMaximize(cellId)}
          onEditEdgeLabel={(edgeId) => setEditingEdgeId(edgeId)}
          onSwapEdgeEnds={(edge) => {
            // Cycle: -> (none/arrow) -> <-> (arrow/arrow) -> -- (none/none) -> <- (arrow/none)
            let from_end = edge.from_end;
            let to_end = edge.to_end;
            if (from_end === "none" && to_end === "arrow") {
              from_end = "arrow";
              to_end = "arrow";
            } else if (from_end === "arrow" && to_end === "arrow") {
              from_end = "none";
              to_end = "none";
            } else if (from_end === "none" && to_end === "none") {
              from_end = "arrow";
              to_end = "none";
            } else {
              from_end = "none";
              to_end = "arrow";
            }
            upsertEdge({ ...edge, from_end, to_end });
          }}
          onCycleEdgeStyle={(edge) => {
            const order: EdgeStyle[] = ["bezier", "straight", "step"];
            const next = order[(order.indexOf(edge.style) + 1) % order.length];
            upsertEdge({ ...edge, style: next });
          }}
          onSetEdgeColor={(edge, color) => upsertEdge({ ...edge, color })}
          onDeleteEdge={deleteSelection}
        />
      )}

      {/* Right-side controls & bottom creation dock */}
      <CanvasChrome
        zoomPercent={Math.round(scale * 100)}
        canUndo={historyTick >= 0 && historyRef.current.canUndo()}
        canRedo={historyTick >= 0 && historyRef.current.canRedo()}
        snapToGrid={snapToGrid}
        snapToObjects={snapToObjects}
        readonly={readonly}
        onZoomIn={() => zoomBy(0.5)}
        onZoomOut={() => zoomBy(-0.5)}
        onResetZoom={() => {
          targetVpRef.current = { ...targetVpRef.current, zoom: 0 };
          zoomCenterRef.current = { x: 0, y: 0 };
          scheduleCameraFrame();
        }}
        onZoomToFit={zoomToFitAll}
        onUndo={handleUndo}
        onRedo={handleRedo}
        onToggleSnapGrid={() => setSnapToGrid((v) => !v)}
        onToggleSnapObjects={() => setSnapToObjects((v) => !v)}
        onToggleReadonly={() => {
          setReadonly((v) => !v);
          closeEdit();
          setEditingEdgeId(null);
        }}
        onEnterTiling={() => {
          setConnectionDropMenu(null);
          setEditingEdgeId(null);
          setViewMode("tiling");
        }}
        onAddCellClick={handleDockAddClick}
        onAddCellDragStart={handleDockDragStart}
      />

      {/* Empty canvas hint */}
      {doc && visibleCells.length === 0 && (
        <div className="wiki-canvas-empty-hint">
          双击空白处添加批注，或从底部工具栏点击 / 拖拽添加卡片
        </div>
      )}
        </>
      )}
    </div>
  );
}
