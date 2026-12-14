import { useState } from "react";
import {
  Archive,
  ArrowLeftRight,
  ChevronDown,
  ChevronUp,
  Expand,
  FileText,
  FolderPlus,
  Maximize2,
  MessageSquareText,
  Palette,
  Pencil,
  Spline,
  StickyNote,
  Trash2,
} from "lucide-react";
import type { CanvasEdge, EdgeStyle, WikiCell } from "../wiki-api";
import { CANVAS_COLORS, type Point } from "./types";

export function CanvasFloatingMenu({
  anchor,
  selectedCells,
  selectedEdge,
  canStore,
  canDelete,
  onEditCell,
  onToggleCollapse,
  onSetColor,
  onConvertNoteMd,
  onStoreCell,
  onDeleteSelection,
  onGroupSelection,
  onZoomToSelection,
  onMaximizeCell,
  onEditEdgeLabel,
  onSwapEdgeEnds,
  onCycleEdgeStyle,
  onSetEdgeColor,
  onDeleteEdge,
}: {
  anchor: Point;
  selectedCells: WikiCell[];
  selectedEdge: CanvasEdge | null;
  canStore: boolean;
  canDelete: boolean;
  onEditCell: (cellId: string) => void;
  onToggleCollapse: (cellId: string) => void;
  onSetColor: (color: string) => void;
  onConvertNoteMd: (cell: WikiCell) => void;
  onStoreCell: (cellId: string) => void;
  onDeleteSelection: () => void;
  onGroupSelection: () => void;
  onZoomToSelection: () => void;
  onMaximizeCell: (cellId: string) => void;
  onEditEdgeLabel: (edgeId: string) => void;
  onSwapEdgeEnds: (edge: CanvasEdge) => void;
  onCycleEdgeStyle: (edge: CanvasEdge) => void;
  onSetEdgeColor: (edge: CanvasEdge, color: string) => void;
  onDeleteEdge: (edgeId: string) => void;
}) {
  const [colorOpen, setColorOpen] = useState(false);

  if (selectedCells.length === 0 && !selectedEdge) return null;

  const singleCell = selectedCells.length === 1 ? selectedCells[0] : null;
  const activeColor = selectedEdge ? selectedEdge.color : (singleCell?.layout?.color ?? "");

  const edgeStyleLabel = (style: EdgeStyle) =>
    style === "bezier" ? "贝塞尔" : style === "straight" ? "直线" : "折线";

  return (
    <div
      className="wiki-canvas-floating-menu"
      style={{ left: `${anchor.x}px`, top: `${anchor.y}px` }}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => e.stopPropagation()}
    >
      <div className="wiki-canvas-floating-bar">
        {selectedEdge ? (
          <>
            <button
              type="button"
              className="wiki-canvas-menu-btn"
              title="编辑连线批注"
              onClick={() => onEditEdgeLabel(selectedEdge.id)}
            >
              <MessageSquareText className="size-3.5" />
            </button>
            <button
              type="button"
              className="wiki-canvas-menu-btn"
              title="切换箭头方向（单向/双向/无箭头）"
              onClick={() => onSwapEdgeEnds(selectedEdge)}
            >
              <ArrowLeftRight className="size-3.5" />
            </button>
            <button
              type="button"
              className="wiki-canvas-menu-btn"
              title={`切换线型（当前：${edgeStyleLabel(selectedEdge.style)}）`}
              onClick={() => onCycleEdgeStyle(selectedEdge)}
            >
              <Spline className="size-3.5" />
            </button>
            <button
              type="button"
              className={`wiki-canvas-menu-btn ${colorOpen ? "is-active" : ""}`}
              title="连线颜色"
              onClick={() => setColorOpen((v) => !v)}
            >
              <Palette className="size-3.5" />
            </button>
            <button
              type="button"
              className="wiki-canvas-menu-btn is-danger"
              title="删除连线"
              onClick={() => onDeleteEdge(selectedEdge.id)}
            >
              <Trash2 className="size-3.5" />
            </button>
          </>
        ) : (
          <>
            {singleCell && (
              <button
                type="button"
                className="wiki-canvas-menu-btn"
                title="编辑卡片"
                onClick={() => onEditCell(singleCell.id)}
              >
                <Pencil className="size-3.5" />
              </button>
            )}
            {singleCell && singleCell.kind !== "group" && (
              <button
                type="button"
                className="wiki-canvas-menu-btn"
                title={singleCell.layout?.collapsed ? "展开卡片" : "折叠卡片"}
                onClick={() => onToggleCollapse(singleCell.id)}
              >
                {singleCell.layout?.collapsed ? (
                  <ChevronDown className="size-3.5" />
                ) : (
                  <ChevronUp className="size-3.5" />
                )}
              </button>
            )}
            {singleCell && (singleCell.kind === "note" || singleCell.kind === "md") && (
              <button
                type="button"
                className="wiki-canvas-menu-btn"
                title={singleCell.kind === "note" ? "转为 Markdown 卡片" : "转为批注卡片"}
                onClick={() => onConvertNoteMd(singleCell)}
              >
                {singleCell.kind === "note" ? (
                  <FileText className="size-3.5" />
                ) : (
                  <StickyNote className="size-3.5" />
                )}
              </button>
            )}
            <button
              type="button"
              className={`wiki-canvas-menu-btn ${colorOpen ? "is-active" : ""}`}
              title="设置卡片颜色"
              onClick={() => setColorOpen((v) => !v)}
            >
              <Palette className="size-3.5" />
            </button>
            {selectedCells.length >= 1 && (
              <button
                type="button"
                className="wiki-canvas-menu-btn"
                title="将所选卡片包入分组"
                onClick={onGroupSelection}
              >
                <FolderPlus className="size-3.5" />
              </button>
            )}
            <button
              type="button"
              className="wiki-canvas-menu-btn"
              title="聚焦选中内容 (Ctrl+S)"
              onClick={onZoomToSelection}
            >
              <Maximize2 className="size-3.5" />
            </button>
            {singleCell && singleCell.kind !== "group" && (
              <button
                type="button"
                data-canvas-maximize-toggle=""
                className="wiki-canvas-menu-btn"
                title="最大化铺满窗口 (Ctrl+D)"
                aria-label="最大化铺满窗口"
                onClick={() => onMaximizeCell(singleCell.id)}
              >
                <Expand className="size-3.5" />
              </button>
            )}
            {singleCell && singleCell.kind !== "group" && (
              <button
                type="button"
                className="wiki-canvas-menu-btn"
                title="移入收纳区"
                disabled={!canStore}
                onClick={() => onStoreCell(singleCell.id)}
              >
                <Archive className="size-3.5" />
              </button>
            )}
            <button
              type="button"
              className="wiki-canvas-menu-btn is-danger"
              title="删除所选"
              disabled={!canDelete}
              onClick={onDeleteSelection}
            >
              <Trash2 className="size-3.5" />
            </button>
          </>
        )}
      </div>

      {colorOpen && (
        <div className="wiki-canvas-color-popover">
          {CANVAS_COLORS.map((preset) => (
            <button
              key={preset.id || "default"}
              type="button"
              title={preset.label}
              className={`wiki-canvas-color-swatch ${activeColor === preset.id ? "is-active" : ""}`}
              style={preset.cssVar ? { backgroundColor: preset.cssVar } : undefined}
              onClick={() => {
                if (selectedEdge) onSetEdgeColor(selectedEdge, preset.id);
                else onSetColor(preset.id);
                setColorOpen(false);
              }}
            />
          ))}
        </div>
      )}
    </div>
  );
}
