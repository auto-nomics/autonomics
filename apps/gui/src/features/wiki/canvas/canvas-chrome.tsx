import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Columns2,
  Ellipsis,
  Grid3X3,
  Lock,
  Magnet,
  Maximize,
  Minus,
  Plus,
  Redo2,
  RotateCcw,
  Settings,
  Undo2,
  Unlock,
} from "lucide-react";
import { INSERTABLE } from "../cell-kinds";
import { KindIcon } from "../cell-renderers";

const DOCK_HORIZONTAL_MARGIN = 14;
const DOCK_DRAG_THRESHOLD_PX = 8;

function CanvasCreationDock({
  onAddCellClick,
  onAddCellDragStart,
}: {
  onAddCellClick: (kind: string) => void;
  onAddCellDragStart: (e: React.PointerEvent, kind: string) => void;
}) {
  const dockRef = useRef<HTMLDivElement | null>(null);
  const measureRef = useRef<HTMLDivElement | null>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const [visibleCount, setVisibleCount] = useState(INSERTABLE.length);
  const [overflowOpen, setOverflowOpen] = useState(false);
  const [menuBounds, setMenuBounds] = useState<{ maxHeight: number; maxWidth: number }>({
    maxHeight: 320,
    maxWidth: 220,
  });

  const recalculate = useCallback(() => {
    const dockEl = dockRef.current;
    const measureEl = measureRef.current;
    const containerEl = dockEl?.parentElement;
    if (!dockEl || !measureEl || !containerEl) return;

    const containerWidth = containerEl.clientWidth;
    const containerHeight = containerEl.clientHeight;
    if (containerWidth <= 0) return;

    const itemEls = measureEl.querySelectorAll<HTMLElement>("[data-dock-measure-item]");
    const moreEl = measureEl.querySelector<HTMLElement>("[data-dock-measure-more]");
    const dividerEl = measureEl.querySelector<HTMLElement>("[data-dock-measure-divider]");
    if (itemEls.length !== INSERTABLE.length || !moreEl) return;

    const itemWidths = Array.from(itemEls, (el) => el.getBoundingClientRect().width);
    const moreWidth = moreEl.getBoundingClientRect().width;
    const dividerWidth = dividerEl ? dividerEl.getBoundingClientRect().width : 0;
    if (moreWidth <= 0 || itemWidths.some((w) => w <= 0)) return;

    const dockStyle = window.getComputedStyle(dockEl);
    const chromeWidth =
      (parseFloat(dockStyle.paddingLeft) || 0) +
      (parseFloat(dockStyle.paddingRight) || 0) +
      (parseFloat(dockStyle.borderLeftWidth) || 0) +
      (parseFloat(dockStyle.borderRightWidth) || 0);
    const gap = parseFloat(dockStyle.columnGap || dockStyle.gap) || 2;
    const maxDockWidth = Math.max(0, containerWidth - DOCK_HORIZONTAL_MARGIN * 2);

    const totalAllWidth =
      chromeWidth +
      itemWidths.reduce((sum, w) => sum + w, 0) +
      gap * Math.max(0, itemWidths.length - 1);

    let nextVisible = INSERTABLE.length;
    if (totalAllWidth > maxDockWidth - 1) {
      let count = 0;
      let itemsWidth = 0;
      for (let i = 0; i < itemWidths.length; i++) {
        const nextItemsWidth = itemsWidth + itemWidths[i];
        const nextCount = i + 1;
        const required =
          chromeWidth +
          nextItemsWidth +
          gap * (nextCount - 1) +
          (dividerWidth > 0 ? gap + dividerWidth : 0) +
          gap +
          moreWidth;
        if (required <= maxDockWidth - 1) {
          itemsWidth = nextItemsWidth;
          count = nextCount;
        } else {
          break;
        }
      }
      nextVisible = count;
    }

    setVisibleCount((prev) => (prev === nextVisible ? prev : nextVisible));
    const nextMaxHeight = Math.max(120, containerHeight > 0 ? containerHeight - 76 : 320);
    const nextMaxWidth = Math.max(120, Math.min(240, maxDockWidth));
    setMenuBounds((prev) =>
      prev.maxHeight === nextMaxHeight && prev.maxWidth === nextMaxWidth
        ? prev
        : { maxHeight: nextMaxHeight, maxWidth: nextMaxWidth },
    );
  }, []);

  useLayoutEffect(() => {
    recalculate();
    const containerEl = dockRef.current?.parentElement;
    if (!containerEl) return;

    const ro = new ResizeObserver(recalculate);
    ro.observe(containerEl);
    if (measureRef.current) ro.observe(measureRef.current);

    let cancelled = false;
    if (typeof document !== "undefined" && document.fonts?.ready) {
      void document.fonts.ready.then(() => {
        if (!cancelled) recalculate();
      });
    }

    return () => {
      cancelled = true;
      ro.disconnect();
    };
  }, [recalculate]);

  useEffect(() => {
    if (visibleCount >= INSERTABLE.length && overflowOpen) {
      setOverflowOpen(false);
    }
  }, [overflowOpen, visibleCount]);

  useEffect(() => {
    if (!overflowOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (!dockRef.current?.contains(e.target as Node)) {
        setOverflowOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOverflowOpen(false);
      }
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [overflowOpen]);

  useEffect(() => () => {
    dragCleanupRef.current?.();
  }, []);

  const visibleKinds = INSERTABLE.slice(0, visibleCount);
  const hiddenKinds = INSERTABLE.slice(visibleCount);

  const handleOverflowItemPointerDown = (e: React.PointerEvent, kind: string) => {
    if (e.button !== 0) return;
    const startX = e.clientX;
    const startY = e.clientY;
    onAddCellDragStart(e, kind);

    dragCleanupRef.current?.();
    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", cleanup);
      window.removeEventListener("pointercancel", cleanup);
      window.removeEventListener("blur", cleanup);
      if (dragCleanupRef.current === cleanup) {
        dragCleanupRef.current = null;
      }
    };
    const onMove = (ev: PointerEvent) => {
      if (Math.hypot(ev.clientX - startX, ev.clientY - startY) >= DOCK_DRAG_THRESHOLD_PX) {
        cleanup();
        setOverflowOpen(false);
      }
    };
    dragCleanupRef.current = cleanup;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", cleanup);
    window.addEventListener("pointercancel", cleanup);
    window.addEventListener("blur", cleanup);
  };

  return (
    <div
      ref={dockRef}
      className="wiki-canvas-dock"
      role="toolbar"
      aria-label="添加画布卡片"
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      {/* Hidden intrinsic-width probe (non-interactive, excluded from a11y tree) */}
      <div ref={measureRef} className="wiki-canvas-dock-measure" aria-hidden="true">
        {INSERTABLE.map((kind) => (
          <span key={kind.name} className="wiki-canvas-dock-btn" data-dock-measure-item={kind.name}>
            <KindIcon kind={kind.name} className="size-4" />
            <span>{kind.label}</span>
          </span>
        ))}
        <span className="wiki-canvas-dock-divider" data-dock-measure-divider="true" />
        <span className="wiki-canvas-dock-btn wiki-canvas-dock-more-btn" data-dock-measure-more="true">
          <Ellipsis className="size-4" />
        </span>
      </div>

      {visibleKinds.map((kind) => (
        <button
          key={kind.name}
          type="button"
          className="wiki-canvas-dock-btn"
          title={`点击或拖拽添加${kind.label}`}
          aria-label={`添加${kind.label}`}
          onClick={() => {
            setOverflowOpen(false);
            onAddCellClick(kind.name);
          }}
          onPointerDown={(e) => {
            if (e.button === 0) onAddCellDragStart(e, kind.name);
          }}
        >
          <KindIcon kind={kind.name} className="size-4" />
          <span>{kind.label}</span>
        </button>
      ))}

      {hiddenKinds.length > 0 && (
        <>
          {visibleKinds.length > 0 && <span className="wiki-canvas-dock-divider" aria-hidden="true" />}
          <button
            type="button"
            className={`wiki-canvas-dock-btn wiki-canvas-dock-more-btn ${overflowOpen ? "is-active" : ""}`}
            data-dock-overflow-trigger="true"
            title={`更多画布卡片 (${hiddenKinds.length})`}
            aria-label="更多画布卡片"
            aria-haspopup="menu"
            aria-expanded={overflowOpen}
            onClick={() => setOverflowOpen((v) => !v)}
          >
            <Ellipsis className="size-4" />
          </button>

          {overflowOpen && (
            <div
              className={`wiki-canvas-dock-overflow-menu ${visibleKinds.length <= 1 ? "is-centered" : ""}`}
              data-dock-overflow-menu="true"
              aria-label="更多画布卡片"
              style={{
                maxHeight: `${menuBounds.maxHeight}px`,
                maxWidth: `${menuBounds.maxWidth}px`,
              }}
            >
              {hiddenKinds.map((kind) => (
                <button
                  key={kind.name}
                  type="button"
                  className="wiki-canvas-dock-overflow-item"
                  title={`点击或拖拽添加${kind.label}`}
                  aria-label={`添加${kind.label}`}
                  onClick={() => {
                    setOverflowOpen(false);
                    onAddCellClick(kind.name);
                  }}
                  onPointerDown={(e) => handleOverflowItemPointerDown(e, kind.name)}
                >
                  <KindIcon kind={kind.name} className="size-4 shrink-0" />
                  <span>{kind.label}</span>
                </button>
              ))}
            </div>
          )}
        </>
      )}
    </div>
  );
}

export function CanvasChrome({
  zoomPercent,
  canUndo,
  canRedo,
  snapToGrid,
  snapToObjects,
  readonly,
  onZoomIn,
  onZoomOut,
  onResetZoom,
  onZoomToFit,
  onUndo,
  onRedo,
  onToggleSnapGrid,
  onToggleSnapObjects,
  onToggleReadonly,
  onEnterTiling,
  onAddCellClick,
  onAddCellDragStart,
}: {
  zoomPercent: number;
  canUndo: boolean;
  canRedo: boolean;
  snapToGrid: boolean;
  snapToObjects: boolean;
  readonly: boolean;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onResetZoom: () => void;
  onZoomToFit: () => void;
  onUndo: () => void;
  onRedo: () => void;
  onToggleSnapGrid: () => void;
  onToggleSnapObjects: () => void;
  onToggleReadonly: () => void;
  onEnterTiling: () => void;
  onAddCellClick: (kind: string) => void;
  onAddCellDragStart: (e: React.PointerEvent, kind: string) => void;
}) {
  const [settingsOpen, setSettingsOpen] = useState(false);

  return (
    <>
      {/* Top-right Obsidian-style vertical controls */}
      <div
        className="wiki-canvas-controls"
        onPointerDown={(e) => e.stopPropagation()}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="wiki-canvas-control-group">
          <button
            type="button"
            className="wiki-canvas-control-btn"
            title="切换到平铺分屏模式 (T)"
            aria-label="平铺分屏模式"
            onClick={onEnterTiling}
          >
            <Columns2 className="size-4" />
          </button>

          <div className="relative">
            <button
              type="button"
              className={`wiki-canvas-control-btn ${settingsOpen ? "is-active" : ""}`}
              title={readonly ? "只读模式（点击解锁）" : "画布设置"}
              aria-label="画布设置"
              onClick={() => {
                if (readonly) onToggleReadonly();
                else setSettingsOpen((v) => !v);
              }}
            >
              {readonly ? <Lock className="size-4" /> : <Settings className="size-4" />}
            </button>
            {settingsOpen && (
              <div className="wiki-canvas-popover">
                <button type="button" className="wiki-canvas-popover-item" onClick={onToggleSnapGrid}>
                  <Grid3X3 className="size-3.5" />
                  <span>网格吸附</span>
                  <span className="ml-auto text-[11px] text-muted-foreground">{snapToGrid ? "开" : "关"}</span>
                </button>
                <button type="button" className="wiki-canvas-popover-item" onClick={onToggleSnapObjects}>
                  <Magnet className="size-3.5" />
                  <span>对象对齐吸附</span>
                  <span className="ml-auto text-[11px] text-muted-foreground">{snapToObjects ? "开" : "关"}</span>
                </button>
                <button
                  type="button"
                  className="wiki-canvas-popover-item"
                  onClick={() => {
                    onToggleReadonly();
                    setSettingsOpen(false);
                  }}
                >
                  {readonly ? <Unlock className="size-3.5" /> : <Lock className="size-3.5" />}
                  <span>{readonly ? "解除只读" : "锁定只读"}</span>
                </button>
              </div>
            )}
          </div>
        </div>

        <div className="wiki-canvas-control-group">
          <button type="button" className="wiki-canvas-control-btn" title="放大" aria-label="放大" onClick={onZoomIn}>
            <Plus className="size-4" />
          </button>
          <button
            type="button"
            className="wiki-canvas-control-btn text-[10px] font-medium"
            title={`重置为 100%（当前 ${zoomPercent}%）`}
            aria-label="重置缩放"
            onClick={onResetZoom}
          >
            <RotateCcw className="size-3.5" />
          </button>
          <button
            type="button"
            className="wiki-canvas-control-btn"
            title="适配全图 (Ctrl+A)"
            aria-label="适配全图"
            onClick={onZoomToFit}
          >
            <Maximize className="size-3.5" />
          </button>
          <button type="button" className="wiki-canvas-control-btn" title="缩小" aria-label="缩小" onClick={onZoomOut}>
            <Minus className="size-4" />
          </button>
        </div>

        {!readonly && (
          <div className="wiki-canvas-control-group">
            <button
              type="button"
              className="wiki-canvas-control-btn"
              title="撤销 (Ctrl/Cmd+Z)"
              aria-label="撤销"
              disabled={!canUndo}
              onClick={onUndo}
            >
              <Undo2 className="size-4" />
            </button>
            <button
              type="button"
              className="wiki-canvas-control-btn"
              title="重做 (Ctrl/Cmd+Shift+Z)"
              aria-label="重做"
              disabled={!canRedo}
              onClick={onRedo}
            >
              <Redo2 className="size-4" />
            </button>
          </div>
        )}
      </div>

      {/* Bottom centered Obsidian-style creation dock */}
      {!readonly && (
        <CanvasCreationDock
          onAddCellClick={onAddCellClick}
          onAddCellDragStart={onAddCellDragStart}
        />
      )}
    </>
  );
}
