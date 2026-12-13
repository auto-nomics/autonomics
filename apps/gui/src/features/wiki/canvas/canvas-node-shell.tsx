import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { Expand, StickyNote } from "lucide-react";
import type { WikiCell } from "../wiki-api";
import { cellKind, groupOf } from "../cell-kinds";
import { cellSummary, KindIcon } from "../cell-renderers";
import { CanvasCellBoundary } from "./canvas-cell-boundary";
import type { ConcreteSide } from "./edge-geometry";
import { colorToCss, type Rect } from "./types";

export type ResizeHandle = "top" | "right" | "bottom" | "left" | "topright" | "bottomright" | "bottomleft" | "topleft";

const EDGE_HANDLES: ConcreteSide[] = ["top", "right", "bottom", "left"];
const CORNER_HANDLES: ResizeHandle[] = ["topright", "bottomright", "bottomleft", "topleft"];

export function CanvasNodeShell({
  cell,
  rect,
  zIndex,
  selected,
  focused,
  editing,
  dragging,
  isPanning = false,
  zoomedOut,
  readonly,
  alwaysKeepLoaded,
  children,
  onMeasuredHeight,
  onPointerDownNode,
  onRequestPan,
  onRequestEdit,
  onResizePointerDown,
  onResizeDoubleClick,
  onConnectionPointerDown,
  onCommitGroupLabel,
  onFullscreenNode,
}: {
  cell: WikiCell;
  rect: Rect;
  zIndex: number;
  selected: boolean;
  focused: boolean;
  editing: boolean;
  dragging: boolean;
  isPanning?: boolean;
  zoomedOut: boolean;
  readonly: boolean;
  alwaysKeepLoaded: boolean;
  children: ReactNode;
  onMeasuredHeight: (cellId: string, height: number) => void;
  onPointerDownNode: (e: ReactPointerEvent, cell: WikiCell) => void;
  onRequestPan: (e: ReactPointerEvent) => void;
  onRequestEdit: (cell: WikiCell) => void;
  onResizePointerDown: (e: ReactPointerEvent, cell: WikiCell, handle: ResizeHandle) => void;
  onResizeDoubleClick: (e: React.MouseEvent, cell: WikiCell, handle: ResizeHandle) => void;
  onConnectionPointerDown: (e: ReactPointerEvent, cell: WikiCell, side: ConcreteSide) => void;
  onCommitGroupLabel?: (cell: WikiCell, label: string) => void;
  onFullscreenNode?: (cell: WikiCell) => void;
}) {
  const nodeRef = useRef<HTMLDivElement>(null);
  const isGroup = cell.kind === "group";
  const isNote = cell.kind === "note";
  const collapsed = Boolean(cell.layout?.collapsed) && !editing && !isGroup;
  const fixedHeight = typeof cell.layout?.height === "number" && !collapsed;
  const interactive = !isGroup && (focused || editing);

  // Group label inline editing
  const groupLabel = isGroup ? groupOf(cell).label : "";
  const [editingGroupLabel, setEditingGroupLabel] = useState(false);
  const [groupDraft, setGroupDraft] = useState(groupLabel);
  const groupInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setGroupDraft(groupLabel);
  }, [groupLabel]);

  useEffect(() => {
    if (editing && isGroup) {
      setEditingGroupLabel(true);
    }
  }, [editing, isGroup]);

  useEffect(() => {
    if (editingGroupLabel) {
      groupInputRef.current?.focus();
      groupInputRef.current?.select();
    }
  }, [editingGroupLabel]);

  // Report natural auto-height so edges, snapping, and layout stay accurate.
  useEffect(() => {
    const el = nodeRef.current;
    if (!el || fixedHeight || isGroup || !cell.id) return;
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const h = Math.round(entry.borderBoxSize?.[0]?.blockSize ?? el.offsetHeight);
        if (h > 0) onMeasuredHeight(cell.id, h);
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [cell.id, fixedHeight, isGroup, onMeasuredHeight]);

  // LOD placeholder when zoomed far out (keep images, groups, focused/editing, and alwaysKeepLoaded mounted)
  const showLodPlaceholder =
    zoomedOut && !editing && !focused && !isGroup && cell.kind !== "image" && !collapsed;

  const accent = colorToCss(cell.layout?.color);
  const computedZ = isGroup ? -Math.max(1, Math.round(rect.width * rect.height)) : zIndex;
  const kindLabel = cellKind(cell.kind).label;
  const summary = cellSummary(cell);

  const handleShellDoubleClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (!editing && !readonly) onRequestEdit(cell);
  };

  return (
    <div
      ref={nodeRef}
      data-cell-id={cell.id}
      data-cell-kind={cell.kind}
      className={[
        "wiki-canvas-node",
        isGroup ? "is-group" : "",
        isNote ? "is-note" : "",
        selected ? "is-selected" : "",
        focused ? "is-focused" : "",
        editing ? "is-editing" : "",
        dragging ? "is-dragging" : "",
        collapsed ? "is-collapsed" : "",
        accent ? "is-themed" : "",
      ]
        .filter(Boolean)
        .join(" ")}
      style={{
        transform: `translate(${rect.x}px, ${rect.y}px)`,
        width: `${rect.width}px`,
        ...(fixedHeight || isGroup ? { height: `${rect.height}px` } : {}),
        zIndex: computedZ,
        ...(accent ? ({ "--wiki-canvas-node-color": accent } as React.CSSProperties) : {}),
      }}
      onClick={(e) => e.stopPropagation()}
    >
      {/* Floating label above group or card kind header (explicit sibling drag handle) */}
      {isGroup ? (
        <div
          className="wiki-canvas-group-label"
          onMouseDown={(e) => {
            if (!editingGroupLabel) e.preventDefault();
          }}
          onPointerDown={(e) => {
            if (!editingGroupLabel) onPointerDownNode(e, cell);
            else e.stopPropagation();
          }}
          onDoubleClick={(e) => {
            e.stopPropagation();
            if (!readonly) setEditingGroupLabel(true);
          }}
        >
          {editingGroupLabel ? (
            <input
              ref={groupInputRef}
              aria-label="分组名称"
              className="wiki-canvas-group-label-input"
              value={groupDraft}
              onChange={(e) => setGroupDraft(e.target.value)}
              onBlur={() => {
                setEditingGroupLabel(false);
                onCommitGroupLabel?.(cell, groupDraft.trim() || "未命名分组");
              }}
              onKeyDown={(e) => {
                e.stopPropagation();
                if (e.key === "Enter") {
                  e.preventDefault();
                  setEditingGroupLabel(false);
                  onCommitGroupLabel?.(cell, groupDraft.trim() || "未命名分组");
                } else if (e.key === "Escape") {
                  e.preventDefault();
                  setGroupDraft(groupLabel);
                  setEditingGroupLabel(false);
                }
              }}
            />
          ) : (
            <span>{groupLabel || "未命名分组"}</span>
          )}
        </div>
      ) : (
        <div
          className="wiki-canvas-node-label"
          onMouseDown={(e) => e.preventDefault()}
          onPointerDown={(e) => onPointerDownNode(e, cell)}
          onDoubleClick={handleShellDoubleClick}
        >
          <KindIcon kind={cell.kind} className="size-3 shrink-0" />
          <span className="truncate">{kindLabel}</span>
          {onFullscreenNode && (
            <button
              type="button"
              className="wiki-canvas-node-expand-btn"
              title="全屏占满容器 (Shift+3)"
              aria-label="全屏占满容器"
              onPointerDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                onFullscreenNode(cell);
              }}
            >
              <Expand className="size-3" />
            </button>
          )}
        </div>
      )}

      {/* Card container: intentionally NOT a drag ancestor of cell content.
          Drag handlers live strictly on sibling shell chrome (label, blocker,
          collapsed bar, group surface) so cell content can never bubble into drag. */}
      <div
        className="wiki-canvas-node-container"
        onPointerDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (isGroup && !selected && !focused) return;
          onPointerDownNode(e, cell);
        }}
      >
        {isGroup ? (
          <div
            className="wiki-canvas-group-surface"
            onPointerDown={(e) => {
              if (selected || focused) onPointerDownNode(e, cell);
            }}
          />
        ) : collapsed ? (
          <div
            className="wiki-canvas-node-collapsed"
            onMouseDown={(e) => e.preventDefault()}
            onPointerDown={(e) => onPointerDownNode(e, cell)}
            onDoubleClick={handleShellDoubleClick}
          >
            <KindIcon kind={cell.kind} className="size-3.5 shrink-0 text-muted-foreground" />
            <span className="truncate text-xs font-medium text-muted-foreground">{summary}</span>
          </div>
        ) : (
          <>
            {isNote && !editing && (
              <div
                className="wiki-canvas-note-badge"
                onMouseDown={(e) => e.preventDefault()}
                onPointerDown={(e) => onPointerDownNode(e, cell)}
              >
                <StickyNote className="size-3" />
                <span>批注</span>
              </div>
            )}
            {showLodPlaceholder && (
              <div
                className="wiki-canvas-node-placeholder"
                onMouseDown={(e) => e.preventDefault()}
                onPointerDown={(e) => onPointerDownNode(e, cell)}
                onDoubleClick={handleShellDoubleClick}
              >
                <span className="line-clamp-3">{summary}</span>
              </div>
            )}
            {(!showLodPlaceholder || alwaysKeepLoaded) && (
              <CanvasCellBoundary
                interactive={interactive}
                editing={editing}
                readonly={readonly}
                isPanning={isPanning}
                onRequestPan={onRequestPan}
                onRequestEdit={() => onRequestEdit(cell)}
                className={`wiki-canvas-node-content ${fixedHeight ? "is-fixed-height" : ""} ${
                  showLodPlaceholder && alwaysKeepLoaded ? "hidden" : ""
                }`}
              >
                {children}
              </CanvasCellBoundary>
            )}
            {/* Sibling shield intercepts pointer/drag/select until the card is focused */}
            {!interactive && (
              <div
                className="wiki-canvas-content-blocker"
                onMouseDown={(e) => e.preventDefault()}
                onDragStart={(e) => e.preventDefault()}
                onPointerDown={(e) => onPointerDownNode(e, cell)}
                onDoubleClick={handleShellDoubleClick}
              />
            )}
          </>
        )}
      </div>

      {/* Edge & corner resize handles + 4 connection ports */}
      {!readonly && !editing && (
        <div className="wiki-canvas-node-handles">
          {EDGE_HANDLES.map((side) => (
            <div
              key={side}
              className="wiki-canvas-resizer"
              data-resize={side}
              onPointerDown={(e) => {
                if (e.target === e.currentTarget) onResizePointerDown(e, cell, side);
              }}
              onDoubleClick={(e) => {
                if (side === "bottom") onResizeDoubleClick(e, cell, side);
              }}
            >
              <button
                type="button"
                className="wiki-canvas-port"
                data-side={side}
                aria-label={`从${side}侧拖出连线`}
                title="拖出连线到其他卡片或空白处新建批注"
                onPointerDown={(e) => onConnectionPointerDown(e, cell, side)}
              />
            </div>
          ))}
          {CORNER_HANDLES.map((corner) => (
            <div
              key={corner}
              className="wiki-canvas-resizer"
              data-resize={corner}
              onPointerDown={(e) => onResizePointerDown(e, cell, corner)}
            />
          ))}
        </div>
      )}
    </div>
  );
}
