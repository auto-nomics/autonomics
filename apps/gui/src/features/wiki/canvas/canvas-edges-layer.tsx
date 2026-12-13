import { useEffect, useRef, useState } from "react";
import type { CanvasEdge } from "../wiki-api";
import { computeEdgeGeometry, oppositeSide, type ComputedEdgeGeometry } from "./edge-geometry";
import { colorToCss, rectToBBox, type DraggingConnection, type Rect } from "./types";

type ComputedEdgeItem = {
  edge: CanvasEdge;
  geom: ComputedEdgeGeometry;
};

function EdgeLabelBox({
  edge,
  midpoint,
  selected,
  editing,
  readonly,
  onSelect,
  onStartEdit,
  onCommit,
  onCancel,
}: {
  edge: CanvasEdge;
  midpoint: { x: number; y: number };
  selected: boolean;
  editing: boolean;
  readonly: boolean;
  onSelect: (edgeId: string) => void;
  onStartEdit: (edgeId: string) => void;
  onCommit: (edgeId: string, label: string) => void;
  onCancel: () => void;
}) {
  const [draft, setDraft] = useState(edge.label);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    setDraft(edge.label);
  }, [edge.label]);

  useEffect(() => {
    if (editing) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [editing]);

  if (!editing && !edge.label.trim()) return null;

  const accent = colorToCss(edge.color);
  return (
    <div
      className={`wiki-canvas-edge-label-wrap ${selected ? "is-selected" : ""} ${editing ? "is-editing" : ""}`}
      style={{
        transform: `translate(${midpoint.x}px, ${midpoint.y}px)`,
        ...(accent ? ({ "--wiki-canvas-node-color": accent } as React.CSSProperties) : {}),
      }}
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => {
        e.stopPropagation();
        if (readonly) return;
        if (selected && !editing) onStartEdit(edge.id);
        else onSelect(edge.id);
      }}
      onDoubleClick={(e) => {
        e.stopPropagation();
        if (!readonly) onStartEdit(edge.id);
      }}
    >
      {editing ? (
        <input
          ref={inputRef}
          aria-label="编辑连线批注"
          className="wiki-canvas-edge-label-input"
          value={draft}
          placeholder="输入关系批注…"
          onChange={(e) => setDraft(e.target.value)}
          onBlur={() => onCommit(edge.id, draft)}
          onKeyDown={(e) => {
            e.stopPropagation();
            if (e.key === "Enter") {
              e.preventDefault();
              onCommit(edge.id, draft);
            } else if (e.key === "Escape") {
              e.preventDefault();
              setDraft(edge.label);
              onCancel();
            }
          }}
        />
      ) : (
        <span className="wiki-canvas-edge-label">{edge.label}</span>
      )}
    </div>
  );
}

export function CanvasEdgesLayer({
  edges,
  nodeRects,
  selectedEdgeId,
  editingEdgeId,
  draggingConnection,
  readonly,
  onSelectEdge,
  onStartEditLabel,
  onCommitLabel,
  onCancelEditLabel,
}: {
  edges: CanvasEdge[];
  nodeRects: Map<string, Rect>;
  selectedEdgeId: string | null;
  editingEdgeId: string | null;
  draggingConnection: DraggingConnection | null;
  readonly: boolean;
  onSelectEdge: (edgeId: string) => void;
  onStartEditLabel: (edgeId: string) => void;
  onCommitLabel: (edgeId: string, label: string) => void;
  onCancelEditLabel: () => void;
}) {
  const computed: ComputedEdgeItem[] = [];
  for (const edge of edges) {
    const fromRect = nodeRects.get(edge.from_cell_id);
    const toRect = nodeRects.get(edge.to_cell_id);
    if (!fromRect || !toRect) continue;
    const geom = computeEdgeGeometry(
      rectToBBox(fromRect),
      edge.from_side,
      edge.from_end,
      rectToBBox(toRect),
      edge.to_side,
      edge.to_end,
      edge.style,
    );
    computed.push({ edge, geom });
  }

  let tempGeom: ComputedEdgeGeometry | null = null;
  if (draggingConnection) {
    const fromRect = nodeRects.get(draggingConnection.fromCellId);
    if (fromRect) {
      const targetRect = draggingConnection.snapTarget
        ? nodeRects.get(draggingConnection.snapTarget.cellId)
        : null;
      const toBox = targetRect
        ? rectToBBox(targetRect)
        : {
            minX: draggingConnection.pointer.x,
            minY: draggingConnection.pointer.y,
            maxX: draggingConnection.pointer.x,
            maxY: draggingConnection.pointer.y,
          };
      const toSide = draggingConnection.snapTarget
        ? draggingConnection.snapTarget.side
        : oppositeSide(draggingConnection.fromSide);
      tempGeom = computeEdgeGeometry(
        rectToBBox(fromRect),
        draggingConnection.fromSide,
        "none",
        toBox,
        toSide,
        "arrow",
        "bezier",
      );
    }
  }

  return (
    <>
      {/* Layer 1: Curve strokes + wide invisible hit-test paths */}
      <svg className="wiki-canvas-edges" aria-label="画布连线层">
        {computed.map(({ edge, geom }) => {
          const selected = selectedEdgeId === edge.id;
          const accent = colorToCss(edge.color);
          return (
            <g
              key={edge.id}
              data-edge-id={edge.id}
              className={`wiki-canvas-edge-group ${selected ? "is-selected" : ""}`}
              style={accent ? ({ "--wiki-canvas-edge-color": accent } as React.CSSProperties) : undefined}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                if (readonly) return;
                if (selected) onStartEditLabel(edge.id);
                else onSelectEdge(edge.id);
              }}
              onDoubleClick={(e) => {
                e.stopPropagation();
                if (!readonly) onStartEditLabel(edge.id);
              }}
            >
              <path className="wiki-canvas-edge-hit" d={geom.pathD} />
              <path className="wiki-canvas-edge-line" d={geom.pathD} />
            </g>
          );
        })}
        {tempGeom && (
          <g className="wiki-canvas-edge-group is-preview">
            <path className="wiki-canvas-edge-line" d={tempGeom.pathD} />
          </g>
        )}
      </svg>

      {/* Layer 2: Dedicated arrowheads SVG layer (matches Obsidian's dual-SVG architecture) */}
      <svg className="wiki-canvas-edges wiki-canvas-edge-ends" aria-hidden="true">
        {computed.map(({ edge, geom }) => {
          const selected = selectedEdgeId === edge.id;
          const accent = colorToCss(edge.color);
          return (
            <g
              key={edge.id}
              className={`wiki-canvas-edge-group ${selected ? "is-selected" : ""}`}
              style={accent ? ({ "--wiki-canvas-edge-color": accent } as React.CSSProperties) : undefined}
            >
              {geom.fromArrow && (
                <g
                  style={{
                    transform: `translate(${geom.fromArrow.point.x}px, ${geom.fromArrow.point.y}px) rotate(${geom.fromArrow.angle}deg)`,
                  }}
                >
                  <polygon className="wiki-canvas-edge-arrow" points="0,0 6.5,10.4 -6.5,10.4" />
                </g>
              )}
              {geom.toArrow && (
                <g
                  style={{
                    transform: `translate(${geom.toArrow.point.x}px, ${geom.toArrow.point.y}px) rotate(${geom.toArrow.angle}deg)`,
                  }}
                >
                  <polygon className="wiki-canvas-edge-arrow" points="0,0 6.5,10.4 -6.5,10.4" />
                </g>
              )}
            </g>
          );
        })}
        {tempGeom?.toArrow && (
          <g className="wiki-canvas-edge-group is-preview">
            <g
              style={{
                transform: `translate(${tempGeom.toArrow.point.x}px, ${tempGeom.toArrow.point.y}px) rotate(${tempGeom.toArrow.angle}deg)`,
              }}
            >
              <polygon className="wiki-canvas-edge-arrow" points="0,0 6.5,10.4 -6.5,10.4" />
            </g>
          </g>
        )}
      </svg>

      {/* Layer 3: Midpoint inline edge annotation labels */}
      {computed.map(({ edge, geom }) => (
        <EdgeLabelBox
          key={`lbl-${edge.id}`}
          edge={edge}
          midpoint={geom.midpoint}
          selected={selectedEdgeId === edge.id}
          editing={editingEdgeId === edge.id}
          readonly={readonly}
          onSelect={onSelectEdge}
          onStartEdit={onStartEditLabel}
          onCommit={onCommitLabel}
          onCancel={onCancelEditLabel}
        />
      ))}
    </>
  );
}
