import { useState } from "react";
import {
  Columns2,
  Grid3X3,
  LayoutGrid,
  Lock,
  Magnet,
  Maximize,
  Minus,
  Network,
  Plus,
  Redo2,
  RotateCcw,
  Rows3,
  Settings,
  Undo2,
  Unlock,
} from "lucide-react";
import { INSERTABLE } from "../cell-kinds";
import { KindIcon } from "../cell-renderers";

export type ArrangeMode = "vertical" | "grid" | "dag";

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
  onArrange,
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
  onArrange: (mode: ArrangeMode) => void;
  onEnterTiling: () => void;
  onAddCellClick: (kind: string) => void;
  onAddCellDragStart: (e: React.PointerEvent, kind: string) => void;
}) {
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [arrangeOpen, setArrangeOpen] = useState(false);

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
                else {
                  setArrangeOpen(false);
                  setSettingsOpen((v) => !v);
                }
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

          {!readonly && (
            <div className="relative">
              <button
                type="button"
                className={`wiki-canvas-control-btn ${arrangeOpen ? "is-active" : ""}`}
                title="一键整理画布排布"
                aria-label="整理排布"
                onClick={() => {
                  setSettingsOpen(false);
                  setArrangeOpen((v) => !v);
                }}
              >
                <LayoutGrid className="size-4" />
              </button>
              {arrangeOpen && (
                <div className="wiki-canvas-popover">
                  <button
                    type="button"
                    className="wiki-canvas-popover-item"
                    onClick={() => {
                      onArrange("vertical");
                      setArrangeOpen(false);
                    }}
                  >
                    <Rows3 className="size-3.5" />
                    <span>整理为纵向流</span>
                  </button>
                  <button
                    type="button"
                    className="wiki-canvas-popover-item"
                    onClick={() => {
                      onArrange("grid");
                      setArrangeOpen(false);
                    }}
                  >
                    <LayoutGrid className="size-3.5" />
                    <span>整理为三列网格</span>
                  </button>
                  <button
                    type="button"
                    className="wiki-canvas-popover-item"
                    onClick={() => {
                      onArrange("dag");
                      setArrangeOpen(false);
                    }}
                  >
                    <Network className="size-3.5" />
                    <span>按连线拓扑分层</span>
                  </button>
                </div>
              )}
            </div>
          )}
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
            title="适配全图 (Shift+1)"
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
        <div
          className="wiki-canvas-dock"
          role="toolbar"
          aria-label="添加画布卡片"
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => e.stopPropagation()}
        >
          {INSERTABLE.map((kind) => (
            <button
              key={kind.name}
              type="button"
              className="wiki-canvas-dock-btn"
              title={`点击或拖拽添加${kind.label}`}
              aria-label={`添加${kind.label}`}
              onClick={() => onAddCellClick(kind.name)}
              onPointerDown={(e) => {
                if (e.button === 0) onAddCellDragStart(e, kind.name);
              }}
            >
              <KindIcon kind={kind.name} className="size-4" />
              <span>{kind.label}</span>
            </button>
          ))}
        </div>
      )}
    </>
  );
}
