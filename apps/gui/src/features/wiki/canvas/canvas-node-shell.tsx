import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { Check, Expand, ExternalLink, Minimize2, Pencil, StickyNote, X } from "lucide-react";
import i18n from "@/i18n";
import { openWikiCell } from "../wiki-state";
import type { WikiCell } from "../wiki-api";
import { cellKind, groupOf } from "../cell-kinds";
import { cellSummary, KindIcon } from "../cell-renderers";
import { isTransientId } from "./canvas-cell-id";
import { CanvasCellBoundary } from "./canvas-cell-boundary";
import type { ConcreteSide } from "./edge-geometry";
import { colorToCss, type Rect } from "./types";

export type ResizeHandle = "top" | "right" | "bottom" | "left" | "topright" | "bottomright" | "bottomleft" | "topleft";

export type CellEditActions = {
  saving: boolean;
  saveDisabled: boolean;
  onCancel: () => void;
  onSave: () => void;
};

const EDGE_HANDLES: ConcreteSide[] = ["top", "right", "bottom", "left"];
const CORNER_HANDLES: ResizeHandle[] = ["topright", "bottomright", "bottomleft", "topleft"];
const MAXIMIZE_DURATION_MS = 240;
const MAXIMIZE_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";

export function CanvasNodeShell({
  cell,
  rect,
  zIndex,
  selected,
  focused,
  editing,
  maximized = false,
  maximizedRect = null,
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
  onToggleMaximize,
  editActions,
}: {
  cell: WikiCell;
  rect: Rect;
  zIndex: number;
  selected: boolean;
  focused: boolean;
  editing: boolean;
  maximized?: boolean;
  maximizedRect?: Rect | null;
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
  onToggleMaximize?: (cell: WikiCell) => void;
  editActions?: CellEditActions;
}) {
  const nodeRef = useRef<HTMLDivElement>(null);
  const isGroup = cell.kind === "group";
  const isNote = cell.kind === "note";
  const collapsed = Boolean(cell.layout?.collapsed) && !editing && !maximized && !isGroup;
  const fixedHeight = (typeof cell.layout?.height === "number" && !collapsed) || maximized;
  // LOD placeholder when zoomed far out (keep images, groups, focused/editing/maximized, and collapsed mounted)
  const showLodPlaceholder =
    zoomedOut && !editing && !focused && !maximized && !isGroup && cell.kind !== "image" && cell.kind !== "excalidraw" && !collapsed;
  // Lock explicit height during LOD placeholder so auto-height cards keep their zoomed-in footprint.
  const lockHeight = fixedHeight || isGroup || showLodPlaceholder;
  const interactive = !isGroup && (focused || editing || maximized);
  const effectiveRect = maximized && maximizedRect ? maximizedRect : rect;

  // Group label inline editing
  const groupLabel = isGroup ? groupOf(cell).label : "";
  const [editingGroupLabel, setEditingGroupLabel] = useState(false);
  const [groupDraft, setGroupDraft] = useState(groupLabel);
  const groupInputRef = useRef<HTMLInputElement>(null);

  // Track geometry for smooth Hyprland-style maximize / restore morphing
  const prevMaximizedRef = useRef(maximized);
  const prevRectRef = useRef<Rect>(effectiveRect);
  const isAnimatingMaximizeRef = useRef(false);
  const activeAnimRef = useRef<Animation | null>(null);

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

  // Cancel any in-flight maximize animation on unmount
  useEffect(() => {
    return () => {
      activeAnimRef.current?.cancel();
      activeAnimRef.current = null;
    };
  }, []);

  // Hyprland-style smooth in-place morph animation when toggling maximize
  useLayoutEffect(() => {
    const el = nodeRef.current;
    const wasMaximized = prevMaximizedRef.current;
    prevMaximizedRef.current = maximized;

    if (!el) {
      prevRectRef.current = effectiveRect;
      return;
    }

    if (wasMaximized === maximized) {
      if (!isAnimatingMaximizeRef.current) {
        const measuredH = lockHeight ? effectiveRect.height : el.offsetHeight || effectiveRect.height;
        prevRectRef.current = {
          x: effectiveRect.x,
          y: effectiveRect.y,
          width: effectiveRect.width,
          height: measuredH,
        };
      }
      return;
    }

    // Determine start rect (respecting mid-flight reversal if toggled rapidly)
    let fromRect = prevRectRef.current;
    if (activeAnimRef.current) {
      try {
        const cs = window.getComputedStyle(el);
        const matrix = new DOMMatrixReadOnly(cs.transform);
        const curW = Number.parseFloat(cs.width);
        const curH = Number.parseFloat(cs.height);
        if (Number.isFinite(curW) && Number.isFinite(curH) && curW > 0 && curH > 0) {
          fromRect = {
            x: Number.isFinite(matrix.m41) ? matrix.m41 : fromRect.x,
            y: Number.isFinite(matrix.m42) ? matrix.m42 : fromRect.y,
            width: curW,
            height: curH,
          };
        }
      } catch {
        // fallback to last recorded rect
      }
      activeAnimRef.current.cancel();
      activeAnimRef.current = null;
    }

    const toHeight =
      maximized || lockHeight
        ? effectiveRect.height
        : el.offsetHeight > 0
          ? el.offsetHeight
          : effectiveRect.height;
    const toRect: Rect = {
      x: effectiveRect.x,
      y: effectiveRect.y,
      width: effectiveRect.width,
      height: toHeight,
    };
    prevRectRef.current = toRect;

    const reduceMotion =
      typeof window !== "undefined" &&
      Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
    if (reduceMotion || typeof el.animate !== "function") {
      el.classList.remove("is-maximize-exiting");
      isAnimatingMaximizeRef.current = false;
      return;
    }

    isAnimatingMaximizeRef.current = true;
    if (!maximized) {
      el.classList.add("is-maximize-exiting");
    } else {
      el.classList.remove("is-maximize-exiting");
    }

    const anim = el.animate(
      [
        {
          transform: `translate(${fromRect.x}px, ${fromRect.y}px)`,
          width: `${fromRect.width}px`,
          height: `${fromRect.height}px`,
        },
        {
          transform: `translate(${toRect.x}px, ${toRect.y}px)`,
          width: `${toRect.width}px`,
          height: `${toRect.height}px`,
        },
      ],
      {
        duration: MAXIMIZE_DURATION_MS,
        easing: MAXIMIZE_EASING,
      },
    );
    activeAnimRef.current = anim;

    const finish = () => {
      if (activeAnimRef.current === anim) {
        activeAnimRef.current = null;
      }
      isAnimatingMaximizeRef.current = false;
      el.classList.remove("is-maximize-exiting");
      if (!maximized && !lockHeight && !collapsed && cell.id) {
        const finalH = Math.round(el.offsetHeight);
        if (finalH > 0) onMeasuredHeight(cell.id, finalH);
      }
    };
    anim.onfinish = finish;
    anim.oncancel = () => {
      if (activeAnimRef.current === anim) {
        activeAnimRef.current = null;
      }
      isAnimatingMaximizeRef.current = false;
      el.classList.remove("is-maximize-exiting");
    };
  }, [cell.id, collapsed, effectiveRect, lockHeight, maximized, onMeasuredHeight]);

  // Report natural auto-height so edges, snapping, and layout stay accurate.
  // Skip while showing the LOD placeholder or collapsed bar so they never clobber real measured height.
  useEffect(() => {
    const el = nodeRef.current;
    if (!el || lockHeight || maximized || collapsed || !cell.id) return;
    const ro = new ResizeObserver((entries) => {
      if (isAnimatingMaximizeRef.current) return;
      for (const entry of entries) {
        const h = Math.round(entry.borderBoxSize?.[0]?.blockSize ?? el.offsetHeight);
        if (h > 0) onMeasuredHeight(cell.id, h);
      }
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [cell.id, collapsed, lockHeight, maximized, onMeasuredHeight]);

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
      data-maximized={maximized ? "true" : undefined}
      className={[
        "wiki-canvas-node",
        isGroup ? "is-group" : "",
        isNote ? "is-note" : "",
        selected ? "is-selected" : "",
        focused || maximized ? "is-focused" : "",
        editing ? "is-editing" : "",
        maximized ? "is-maximized" : "",
        dragging ? "is-dragging" : "",
        collapsed ? "is-collapsed" : "",
        accent ? "is-themed" : "",
      ]
        .filter(Boolean)
        .join(" ")}
      style={{
        transform: `translate(${effectiveRect.x}px, ${effectiveRect.y}px)`,
        width: `${effectiveRect.width}px`,
        ...(lockHeight ? { height: `${effectiveRect.height}px` } : {}),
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
          className={`wiki-canvas-node-label ${editing && editActions ? "has-edit-actions" : ""}`}
          onMouseDown={(e) => e.preventDefault()}
          onPointerDown={(e) => {
            if (maximized || editing) {
              e.stopPropagation();
              return;
            }
            onPointerDownNode(e, cell);
          }}
          onDoubleClick={(e) => {
            e.stopPropagation();
            if (maximized) {
              onToggleMaximize?.(cell);
              return;
            }
            if (editing) return;
            handleShellDoubleClick(e);
          }}
        >
          {maximized || (editing && editActions) ? (
            <>
              <div className="flex min-w-0 items-center gap-1.5">
                <KindIcon kind={cell.kind} className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="shrink-0 font-medium text-muted-foreground">{kindLabel}</span>
                {maximized && (
                  <span className="min-w-0 truncate text-xs font-medium text-foreground">{summary}</span>
                )}
              </div>
              <div className="flex shrink-0 items-center gap-1" data-canvas-edit-actions={editing && editActions ? "" : undefined}>
                {editing && editActions && (
                  <>
                    <button
                      type="button"
                      className="wiki-canvas-node-max-btn"
                      title="取消编辑"
                      disabled={editActions.saving}
                      onPointerDown={(e) => e.stopPropagation()}
                      onClick={(e) => {
                        e.stopPropagation();
                        editActions.onCancel();
                      }}
                    >
                      <X className="size-3" />
                      <span>取消</span>
                    </button>
                    <button
                      type="button"
                      className="wiki-canvas-node-max-btn is-primary"
                      title="保存 (Shift+Enter)"
                      disabled={editActions.saveDisabled}
                      onPointerDown={(e) => e.stopPropagation()}
                      onClick={(e) => {
                        e.stopPropagation();
                        editActions.onSave();
                      }}
                    >
                      <Check className="size-3" />
                      <span>保存</span>
                    </button>
                  </>
                )}
                {maximized && !readonly && !editing && (
                  <button
                    type="button"
                    className="wiki-canvas-node-max-btn"
                    title="编辑卡片"
                    aria-label="编辑卡片"
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={(e) => {
                      e.stopPropagation();
                      onRequestEdit(cell);
                    }}
                  >
                    <Pencil className="size-3" />
                    <span>编辑</span>
                  </button>
                )}
                {onToggleMaximize && (
                  maximized ? (
                    <button
                      type="button"
                      data-canvas-maximize-toggle=""
                      className="wiki-canvas-node-max-btn is-primary"
                      title="还原窗口大小 (Ctrl+D / Esc)"
                      aria-label="还原窗口大小"
                      onPointerDown={(e) => e.stopPropagation()}
                      onClick={(e) => {
                        e.stopPropagation();
                        onToggleMaximize(cell);
                      }}
                    >
                      <Minimize2 className="size-3" />
                      <span>还原</span>
                    </button>
                  ) : (
                    <button
                      type="button"
                      data-canvas-maximize-toggle=""
                      className="wiki-canvas-node-expand-btn"
                      title="最大化铺满窗口 (Ctrl+D)"
                      aria-label="最大化铺满窗口"
                      onPointerDown={(e) => e.stopPropagation()}
                      onClick={(e) => {
                        e.stopPropagation();
                        onToggleMaximize(cell);
                      }}
                    >
                      <Expand className="size-3" />
                    </button>
                  )
                )}
              </div>
            </>
          ) : (
            <>
              <KindIcon kind={cell.kind} className="size-3 shrink-0" />
              <span className="truncate">{cell.title || kindLabel}</span>
              {!isTransientId(cell.id) && (
                <button
                  type="button"
                  className="wiki-canvas-node-expand-btn"
                  title={i18n.t("wiki:cellLibrary.open")}
                  aria-label={i18n.t("wiki:cellLibrary.open")}
                  onPointerDown={(event) => event.stopPropagation()}
                  onClick={(event) => {
                    event.stopPropagation();
                    openWikiCell(cell.id, summary);
                  }}
                >
                  <ExternalLink className="size-3" />
                </button>
              )}
              {onToggleMaximize && (
                <button
                  type="button"
                  data-canvas-maximize-toggle=""
                  className="wiki-canvas-node-expand-btn"
                  title="最大化铺满窗口 (Ctrl+D)"
                  aria-label="最大化铺满窗口"
                  onPointerDown={(e) => e.stopPropagation()}
                  onClick={(e) => {
                    e.stopPropagation();
                    onToggleMaximize(cell);
                  }}
                >
                  <Expand className="size-3" />
                </button>
              )}
            </>
          )}
        </div>
      )}

      {/* Card container: intentionally NOT a drag ancestor of cell content.
          Drag handlers live strictly on sibling shell chrome (label, blocker,
          collapsed bar, group surface) so cell content can never bubble into drag. */}
      <div
        className="wiki-canvas-node-container"
        onPointerDown={(e) => {
          if (maximized) {
            e.stopPropagation();
            return;
          }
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
                onPointerDown={(e) => {
                  if (maximized) {
                    e.stopPropagation();
                    return;
                  }
                  onPointerDownNode(e, cell);
                }}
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
                <KindIcon kind={cell.kind} className="shrink-0" />
                <span className="line-clamp-3">{summary}</span>
              </div>
            )}
            {(!showLodPlaceholder || alwaysKeepLoaded) && (
              <CanvasCellBoundary
                interactive={interactive}
                editing={editing}
                readonly={readonly}
                isPanning={maximized ? false : isPanning}
                onRequestPan={maximized ? undefined : onRequestPan}
                onRequestEdit={() => onRequestEdit(cell)}
                className={`wiki-canvas-node-content ${fixedHeight ? "is-fixed-height" : ""} ${
                  maximized &&
                  (cell.kind === "agent" ||
                    cell.kind === "acp" ||
                    cell.kind === "excalidraw" ||
                    // A Markdown cell being edited fills its pane instead of
                    // sitting in a short strip under the toolbar.
                    (editing && (cell.kind === "md" || cell.kind === "note")))
                    ? "is-fill"
                    : ""
                } ${showLodPlaceholder && alwaysKeepLoaded ? "hidden" : ""}`}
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
      {!readonly && !editing && !maximized && (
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
