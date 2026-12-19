import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import {
  Archive,
  Check,
  Columns2,
  Expand,
  ExternalLink,
  FlipHorizontal2,
  GripVertical,
  LayoutGrid,
  LayoutPanelLeft,
  Minimize2,
  Pencil,
  Plus,
  Scale,
  Trash2,
  Workflow,
  X,
} from "lucide-react";
import i18n from "@/i18n";
import { openWikiCell } from "../wiki-state";
import { isTransientId } from "./canvas-cell-id";
import { INSERTABLE, cellKind } from "../cell-kinds";
import { cellSummary, KindIcon } from "../cell-renderers";
import type { WikiCell } from "../wiki-api";
import { CanvasCellBoundary } from "./canvas-cell-boundary";
import type { CellEditActions } from "./canvas-node-shell";
import {
  countLeaves,
  type DropZone,
  type SplitDirection,
  type TileNode,
  type TilingPreset,
} from "./canvas-tiling-tree";
import { colorToCss } from "./types";

type DragState = {
  sourceCellId: string;
  sourceTitle: string;
  sourceKind: string;
  clientX: number;
  clientY: number;
  targetCellId: string | null;
  zone: DropZone | null;
};

const DROP_ZONE_LABEL: Record<DropZone, string> = {
  center: "交换窗格位置",
  left: "停靠到左侧",
  right: "停靠到右侧",
  top: "停靠到上方",
  bottom: "停靠到下方",
};

function computeDropZone(rect: DOMRect, clientX: number, clientY: number): DropZone {
  const rx = (clientX - rect.left) / Math.max(1, rect.width);
  const ry = (clientY - rect.top) / Math.max(1, rect.height);
  const edge = 0.26;
  const dLeft = rx;
  const dRight = 1 - rx;
  const dTop = ry;
  const dBottom = 1 - ry;
  const minEdge = Math.min(dLeft, dRight, dTop, dBottom);
  if (minEdge > edge) return "center";
  if (minEdge === dLeft) return "left";
  if (minEdge === dRight) return "right";
  if (minEdge === dTop) return "top";
  return "bottom";
}

export function CanvasTilingView({
  tree,
  cellsById,
  focusedCellId,
  editingCellId,
  maximizedCellId,
  preset,
  readonly,
  canStore,
  canDelete,
  onSelectCell,
  onEditCell,
  onToggleMaximizeCell,
  onStoreCell,
  onDeleteCell,
  onSwitchToCanvas,
  onChangePreset,
  onResizeSplit,
  onToggleSplitDirection,
  onPromoteToMaster,
  onEqualize,
  onDockPane,
  onAddCell,
  renderCellBody,
  getEditActions,
}: {
  tree: TileNode | null;
  cellsById: Map<string, WikiCell>;
  focusedCellId: string | null;
  editingCellId: string | null;
  maximizedCellId: string | null;
  preset: TilingPreset;
  readonly: boolean;
  canStore: boolean;
  canDelete: boolean;
  onSelectCell: (cellId: string) => void;
  onEditCell: (cellId: string) => void;
  onToggleMaximizeCell: (cellId: string) => void;
  onStoreCell: (cellId: string) => void;
  onDeleteCell: (cellId: string) => void;
  onSwitchToCanvas: () => void;
  onChangePreset: (preset: TilingPreset) => void;
  onResizeSplit: (splitId: string, ratio: number) => void;
  onToggleSplitDirection: (cellId: string) => void;
  onPromoteToMaster: (cellId: string) => void;
  onEqualize: () => void;
  onDockPane: (sourceCellId: string, targetCellId: string, zone: DropZone) => void;
  onAddCell: (kind: string) => void;
  renderCellBody: (cell: WikiCell, editingHere: boolean, fillContainer?: boolean) => ReactNode;
  getEditActions?: (cell: WikiCell) => CellEditActions | undefined;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const paneRectsRef = useRef<Map<string, DOMRect>>(new Map());
  const prevMaximizedIdRef = useRef<string | null>(maximizedCellId);
  const activeMaxAnimRef = useRef<Animation | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [resizing, setResizing] = useState(false);
  const [dragState, setDragState] = useState<DragState | null>(null);

  const totalPanes = countLeaves(tree);
  const tileableKinds = INSERTABLE.filter((k) => k.name !== "group");

  const capturePaneRects = useCallback(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const panes = stage.querySelectorAll<HTMLElement>("[data-tiling-pane-id]");
    const next = new Map<string, DOMRect>();
    for (const pane of panes) {
      const id = pane.dataset.tilingPaneId;
      if (id) next.set(id, pane.getBoundingClientRect());
    }
    paneRectsRef.current = next;
  }, []);

  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const ro = new ResizeObserver(() => {
      if (!activeMaxAnimRef.current) capturePaneRects();
    });
    ro.observe(stage);
    return () => {
      ro.disconnect();
      activeMaxAnimRef.current?.cancel();
      activeMaxAnimRef.current = null;
    };
  }, [capturePaneRects]);

  // Smooth Hyprland-style FLIP morph when toggling pane maximize inside the tiling stage
  useLayoutEffect(() => {
    const prevId = prevMaximizedIdRef.current;
    prevMaximizedIdRef.current = maximizedCellId;

    const stage = stageRef.current;
    if (!stage) return;

    const targetId = maximizedCellId ?? prevId;
    if (prevId === maximizedCellId || !targetId) {
      if (!activeMaxAnimRef.current) capturePaneRects();
      return;
    }

    const paneEl = stage.querySelector<HTMLElement>(`[data-tiling-pane-id="${CSS.escape(targetId)}"]`);
    const fromRect = paneRectsRef.current.get(targetId);
    if (!paneEl || !fromRect) {
      capturePaneRects();
      return;
    }

    const reduceMotion =
      typeof window !== "undefined" &&
      Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
    activeMaxAnimRef.current?.cancel();
    activeMaxAnimRef.current = null;

    const toRect = paneEl.getBoundingClientRect();
    paneRectsRef.current.set(targetId, toRect);

    if (reduceMotion || typeof paneEl.animate !== "function" || toRect.width <= 0 || toRect.height <= 0) {
      return;
    }

    const dx = fromRect.left - toRect.left;
    const dy = fromRect.top - toRect.top;
    const sx = fromRect.width / toRect.width;
    const sy = fromRect.height / toRect.height;

    if (Math.abs(dx) < 1 && Math.abs(dy) < 1 && Math.abs(sx - 1) < 0.005 && Math.abs(sy - 1) < 0.005) {
      return;
    }

    const exiting = !maximizedCellId;
    if (exiting) paneEl.classList.add("is-maximize-exiting");
    const anim = paneEl.animate(
      [
        { transform: `translate(${dx}px, ${dy}px) scale(${sx}, ${sy})`, transformOrigin: "top left" },
        { transform: "none", transformOrigin: "top left" },
      ],
      {
        duration: 220,
        easing: "cubic-bezier(0.22, 1, 0.36, 1)",
      },
    );
    activeMaxAnimRef.current = anim;
    const cleanup = () => {
      if (activeMaxAnimRef.current === anim) activeMaxAnimRef.current = null;
      paneEl.classList.remove("is-maximize-exiting");
      capturePaneRects();
    };
    anim.onfinish = cleanup;
    anim.oncancel = cleanup;
  }, [capturePaneRects, maximizedCellId, tree]);

  // Close add menu when clicking outside
  useEffect(() => {
    if (!addOpen) return;
    const onDown = (e: PointerEvent) => {
      if (e.target instanceof Element && e.target.closest("[data-tiling-add-menu]")) return;
      setAddOpen(false);
    };
    document.addEventListener("pointerdown", onDown, true);
    return () => document.removeEventListener("pointerdown", onDown, true);
  }, [addOpen]);

  const startSplitResize = useCallback(
    (e: ReactPointerEvent<HTMLDivElement>, splitId: string, direction: SplitDirection) => {
      if (e.button !== 0) return;
      e.stopPropagation();
      e.preventDefault();
      const splitEl = e.currentTarget.parentElement;
      if (!splitEl) return;
      const rect = splitEl.getBoundingClientRect();
      setResizing(true);

      const prevent = (ev: Event) => ev.preventDefault();
      document.addEventListener("selectstart", prevent, true);
      document.addEventListener("dragstart", prevent, true);
      let ended = false;

      const onUp = () => {
        if (ended) return;
        ended = true;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onUp);
        window.removeEventListener("blur", onUp);
        document.removeEventListener("selectstart", prevent, true);
        document.removeEventListener("dragstart", prevent, true);
        setResizing(false);
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.buttons === 0) {
          onUp();
          return;
        }
        const ratio =
          direction === "horizontal"
            ? (ev.clientX - rect.left) / Math.max(1, rect.width)
            : (ev.clientY - rect.top) / Math.max(1, rect.height);
        onResizeSplit(splitId, ratio);
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onUp);
      window.addEventListener("blur", onUp);
    },
    [onResizeSplit],
  );

  const startPaneDrag = useCallback(
    (e: ReactPointerEvent<HTMLElement>, cell: WikiCell) => {
      if (e.button !== 0 || totalPanes < 2) return;
      e.stopPropagation();
      const startX = e.clientX;
      const startY = e.clientY;
      const title = cellSummary(cell);
      let active = false;
      let latestTarget: string | null = null;
      let latestZone: DropZone | null = null;
      let ended = false;

      const prevent = (ev: Event) => ev.preventDefault();
      document.addEventListener("selectstart", prevent, true);
      document.addEventListener("dragstart", prevent, true);

      const cleanup = () => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        window.removeEventListener("blur", onCancel);
        document.removeEventListener("selectstart", prevent, true);
        document.removeEventListener("dragstart", prevent, true);
        setDragState(null);
      };

      const onCancel = () => {
        if (ended) return;
        ended = true;
        cleanup();
      };

      const onUp = () => {
        if (ended) return;
        ended = true;
        const target = latestTarget;
        const zone = latestZone;
        cleanup();
        if (active && target && zone && target !== cell.id) {
          onDockPane(cell.id, target, zone);
        }
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.buttons === 0) {
          onCancel();
          return;
        }
        if (!active && Math.hypot(ev.clientX - startX, ev.clientY - startY) < 6) return;
        if (!active) {
          active = true;
          window.getSelection()?.removeAllRanges();
        }
        // Hit-test target pane under pointer
        const panes = rootRef.current?.querySelectorAll<HTMLElement>("[data-tiling-pane-id]") ?? [];
        let hitId: string | null = null;
        let hitZone: DropZone | null = null;
        for (const paneEl of panes) {
          const paneId = paneEl.dataset.tilingPaneId ?? "";
          if (!paneId || paneId === cell.id) continue;
          const r = paneEl.getBoundingClientRect();
          if (ev.clientX >= r.left && ev.clientX <= r.right && ev.clientY >= r.top && ev.clientY <= r.bottom) {
            hitId = paneId;
            hitZone = computeDropZone(r, ev.clientX, ev.clientY);
            break;
          }
        }
        latestTarget = hitId;
        latestZone = hitZone;
        setDragState({
          sourceCellId: cell.id,
          sourceTitle: title,
          sourceKind: cell.kind,
          clientX: ev.clientX,
          clientY: ev.clientY,
          targetCellId: hitId,
          zone: hitZone,
        });
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
      window.addEventListener("blur", onCancel);
    },
    [onDockPane, totalPanes],
  );

  const renderNode = (node: TileNode): ReactNode => {
    if (node.type === "split") {
      const isHorizontal = node.direction === "horizontal";
      return (
        <div
          key={node.id}
          className={`wiki-tiling-split ${isHorizontal ? "is-horizontal" : "is-vertical"}`}
        >
          <div className="wiki-tiling-branch" style={{ flexGrow: node.ratio }}>
            {renderNode(node.first)}
          </div>
          <div
            role="separator"
            aria-orientation={isHorizontal ? "vertical" : "horizontal"}
            title="拖拽调整分屏比例（双击重置为 1:1）"
            className={`wiki-tiling-gutter ${isHorizontal ? "is-horizontal" : "is-vertical"}`}
            onPointerDown={(e) => startSplitResize(e, node.id, node.direction)}
            onDoubleClick={(e) => {
              e.stopPropagation();
              onResizeSplit(node.id, 0.5);
            }}
          />
          <div className="wiki-tiling-branch" style={{ flexGrow: 1 - node.ratio }}>
            {renderNode(node.second)}
          </div>
        </div>
      );
    }

    const cell = cellsById.get(node.cellId);
    if (!cell) return null;
    const isMaximized = maximizedCellId === cell.id;
    const isFocused = focusedCellId === cell.id || isMaximized;
    const editingHere = editingCellId === cell.id;
    const editActions = editingHere ? getEditActions?.(cell) : undefined;
    const accent = colorToCss(cell.layout?.color);
    const kindLabel = cellKind(cell.kind).label;
    const summary = cellSummary(cell);
    const isDragSource = dragState?.sourceCellId === cell.id;
    const dropZone = dragState?.targetCellId === cell.id ? dragState.zone : null;

    return (
      <section
        key={node.id}
        data-tiling-pane-id={cell.id}
        data-cell-id={cell.id}
        data-cell-kind={cell.kind}
        data-maximized={isMaximized ? "true" : undefined}
        className={[
          "wiki-tiling-pane",
          isFocused ? "is-focused" : "",
          editingHere ? "is-editing" : "",
          isMaximized ? "is-maximized" : "",
          isDragSource ? "is-drag-source" : "",
          accent ? "is-themed" : "",
        ]
          .filter(Boolean)
          .join(" ")}
        style={accent ? ({ "--wiki-canvas-node-color": accent } as React.CSSProperties) : undefined}
        onPointerDownCapture={() => {
          if (focusedCellId !== cell.id) onSelectCell(cell.id);
        }}
      >
        <header
          className={`wiki-tiling-pane-header ${totalPanes >= 2 && !isMaximized ? "is-draggable" : ""}`}
          onMouseDown={(e) => {
            if (!(e.target instanceof Element && e.target.closest("button"))) {
              e.preventDefault();
            }
          }}
          onPointerDown={(e) => {
            if (isMaximized) return;
            if (e.target instanceof Element && e.target.closest("button")) return;
            startPaneDrag(e, cell);
          }}
          onDoubleClick={(e) => {
            if (e.target instanceof Element && e.target.closest("button")) return;
            e.stopPropagation();
            if (isMaximized) {
              onToggleMaximizeCell(cell.id);
              return;
            }
            if (!readonly && !editingHere) onEditCell(cell.id);
          }}
        >
          <div className="flex min-w-0 items-center gap-1.5">
            {totalPanes >= 2 && !isMaximized && (
              <GripVertical className="size-3 shrink-0 text-muted-foreground/70" aria-hidden="true" />
            )}
            <KindIcon kind={cell.kind} className="size-3.5 shrink-0 text-muted-foreground" />
            <span className="shrink-0 text-[11px] font-medium text-muted-foreground">{kindLabel}</span>
            <span className="min-w-0 truncate text-xs font-medium text-foreground">{summary}</span>
          </div>
          <div className="wiki-tiling-pane-actions">
            {!isTransientId(cell.id) && (
              <button
                type="button"
                className="wiki-tiling-pane-btn"
                title={i18n.t("wiki:cellLibrary.open")}
                aria-label={i18n.t("wiki:cellLibrary.open")}
                onClick={() => openWikiCell(cell.id, summary)}
              >
                <ExternalLink className="size-3.5" />
              </button>
            )}
            {editActions && (
              <div className="mr-1 inline-flex items-center gap-1" data-canvas-edit-actions="">
                <button
                  type="button"
                  className="wiki-canvas-node-max-btn"
                  title="取消编辑"
                  disabled={editActions.saving}
                  onClick={editActions.onCancel}
                >
                  <X className="size-3" />
                  <span>取消</span>
                </button>
                <button
                  type="button"
                  className="wiki-canvas-node-max-btn is-primary"
                  title="保存 (Shift+Enter)"
                  disabled={editActions.saveDisabled}
                  onClick={editActions.onSave}
                >
                  <Check className="size-3" />
                  <span>保存</span>
                </button>
              </div>
            )}
            {totalPanes >= 2 && !isMaximized && (
              <button
                type="button"
                className="wiki-tiling-pane-btn"
                title="旋转该窗格分割方向"
                aria-label="旋转分割方向"
                onClick={() => onToggleSplitDirection(cell.id)}
              >
                <FlipHorizontal2 className="size-3.5" />
              </button>
            )}
            {!readonly && !editingHere && (
              <button
                type="button"
                className="wiki-tiling-pane-btn"
                title="编辑卡片"
                aria-label="编辑卡片"
                onClick={() => onEditCell(cell.id)}
              >
                <Pencil className="size-3.5" />
              </button>
            )}
            <button
              type="button"
              data-canvas-maximize-toggle=""
              className={`wiki-tiling-pane-btn ${isMaximized ? "is-active" : ""}`}
              title={isMaximized ? "还原窗口大小 (Ctrl+D / Esc)" : "最大化铺满窗口 (Ctrl+D)"}
              aria-label={isMaximized ? "还原窗口大小" : "最大化铺满窗口"}
              onClick={() => onToggleMaximizeCell(cell.id)}
            >
              {isMaximized ? <Minimize2 className="size-3.5" /> : <Expand className="size-3.5" />}
            </button>
            {!readonly && canStore && (
              <button
                type="button"
                className="wiki-tiling-pane-btn"
                title="收纳卡片（保留内容）"
                aria-label="收纳卡片"
                onClick={() => onStoreCell(cell.id)}
              >
                <Archive className="size-3.5" />
              </button>
            )}
            {!readonly && canDelete && (
              <button
                type="button"
                className="wiki-tiling-pane-btn is-danger"
                title="删除卡片"
                aria-label="删除卡片"
                onClick={() => onDeleteCell(cell.id)}
              >
                <Trash2 className="size-3.5" />
              </button>
            )}
          </div>
        </header>

        <CanvasCellBoundary
          interactive
          editing={editingHere}
          readonly={readonly}
          onRequestEdit={() => onEditCell(cell.id)}
          className={`wiki-tiling-pane-body ${
            cell.kind === "agent" ||
            cell.kind === "acp" ||
            cell.kind === "excalidraw" ||
            // A Markdown cell being edited fills its pane (see canvas-node-shell).
            (editingHere && (cell.kind === "md" || cell.kind === "note"))
              ? "is-fill"
              : ""
          }`}
        >
          {renderCellBody(
            cell,
            editingHere,
            cell.kind === "agent" ||
              cell.kind === "acp" ||
              isMaximized ||
              (editingHere && (cell.kind === "md" || cell.kind === "note")),
          )}
        </CanvasCellBoundary>

        {dropZone && (
          <div className={`wiki-tiling-drop-overlay is-${dropZone}`} aria-hidden="true">
            <span className="wiki-tiling-drop-badge">{DROP_ZONE_LABEL[dropZone]}</span>
          </div>
        )}
      </section>
    );
  };

  return (
    <div
      ref={rootRef}
      className={`wiki-tiling-view ${resizing || dragState ? "is-dragging" : ""}`}
      data-tiling-dragging={resizing || dragState ? "true" : undefined}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
    >
      {/* Compact top Tiling bar */}
      <div className="wiki-tiling-toolbar" role="toolbar" aria-label="平铺模式控制栏">
        <div className="wiki-tiling-segmented" role="group" aria-label="视图模式">
          <button
            type="button"
            className="wiki-tiling-seg-btn"
            title="切回自由画布（保留原有坐标与连线）"
            onClick={onSwitchToCanvas}
          >
            <Workflow className="size-3.5" />
            <span>画布</span>
          </button>
          <button type="button" className="wiki-tiling-seg-btn is-active" aria-pressed="true">
            <Columns2 className="size-3.5" />
            <span>平铺</span>
          </button>
        </div>

        <span className="wiki-tiling-sep" aria-hidden="true" />

        <div className="wiki-tiling-segmented" role="group" aria-label="平铺算法">
          <button
            type="button"
            className={`wiki-tiling-seg-btn ${preset === "bsp" ? "is-active" : ""}`}
            title="BSP 二叉空间分割（按比例递归切分）"
            onClick={() => onChangePreset("bsp")}
          >
            <LayoutGrid className="size-3.5" />
            <span>BSP</span>
          </button>
          <button
            type="button"
            className={`wiki-tiling-seg-btn ${preset === "master-stack" ? "is-active" : ""}`}
            title="主副栏平铺（左侧主窗格 + 右侧纵向堆叠）"
            onClick={() => onChangePreset("master-stack")}
          >
            <LayoutPanelLeft className="size-3.5" />
            <span>主副栏</span>
          </button>
        </div>

        {totalPanes >= 2 && (
          <>
            <span className="wiki-tiling-sep" aria-hidden="true" />
            <button
              type="button"
              className="wiki-tiling-tool-btn"
              title="旋转当前窗格分割方向"
              disabled={!focusedCellId}
              onClick={() => focusedCellId && onToggleSplitDirection(focusedCellId)}
            >
              <FlipHorizontal2 className="size-3.5" />
              <span className="hidden sm:inline">旋转分割</span>
            </button>
            <button
              type="button"
              className="wiki-tiling-tool-btn"
              title="将当前窗格设为主窗格"
              disabled={!focusedCellId}
              onClick={() => focusedCellId && onPromoteToMaster(focusedCellId)}
            >
              <LayoutPanelLeft className="size-3.5" />
              <span className="hidden md:inline">设为主窗格</span>
            </button>
            <button
              type="button"
              className="wiki-tiling-tool-btn"
              title="均分所有分屏比例"
              onClick={onEqualize}
            >
              <Scale className="size-3.5" />
              <span className="hidden sm:inline">均分</span>
            </button>
          </>
        )}

        <div className="ml-auto flex items-center gap-1.5">
          <span className="hidden text-[11px] text-muted-foreground lg:inline">
            {totalPanes} 个窗格 · 拖拽标题栏可交换或贴边分割
          </span>
          {!readonly && (
            <div className="relative" data-tiling-add-menu="">
              <button
                type="button"
                className={`wiki-tiling-tool-btn is-primary ${addOpen ? "is-active" : ""}`}
                onClick={() => setAddOpen((v) => !v)}
              >
                <Plus className="size-3.5" />
                <span>添加卡片</span>
              </button>
              {addOpen && (
                <div className="wiki-tiling-add-popover">
                  {tileableKinds.map((kind) => (
                    <button
                      key={kind.name}
                      type="button"
                      className="wiki-canvas-popover-item"
                      onClick={() => {
                        setAddOpen(false);
                        onAddCell(kind.name);
                      }}
                    >
                      <KindIcon kind={kind.name} className="size-3.5" />
                      <span>新建{kind.label}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      </div>

      {/* Main BSP / Master-Stack tiling workspace */}
      <div ref={stageRef} className="wiki-tiling-stage">
        {tree ? (
          renderNode(tree)
        ) : (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
            <p className="m-0 text-sm text-muted-foreground">当前没有可平铺的卡片</p>
            {!readonly && (
              <div className="flex flex-wrap items-center justify-center gap-1.5">
                {tileableKinds.map((kind) => (
                  <button
                    key={kind.name}
                    type="button"
                    className="wiki-tiling-tool-btn"
                    onClick={() => onAddCell(kind.name)}
                  >
                    <KindIcon kind={kind.name} className="size-3.5" />
                    <span>{kind.label}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        )}
      </div>

      {/* Floating drag ghost pill while dragging a pane header */}
      {dragState && (
        <div
          className="wiki-tiling-drag-ghost"
          style={{
            transform: `translate(${dragState.clientX + 12}px, ${dragState.clientY + 12}px)`,
          }}
        >
          <KindIcon kind={dragState.sourceKind} className="size-3.5 shrink-0" />
          <span className="max-w-44 truncate">{dragState.sourceTitle}</span>
        </div>
      )}
    </div>
  );
}
