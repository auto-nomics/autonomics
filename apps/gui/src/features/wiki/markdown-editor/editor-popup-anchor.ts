import type { EditorView } from "@codemirror/view";

/** Where an editor popup is placed, relative to the editor's root element. */
export type EditorPopupAnchor = {
  left: number;
  top: number;
  above?: boolean;
};

/**
 * Place a popup under the caret (above it when the line is close to the bottom
 * of the scroll container). Coordinates are local to `rootEl` and corrected
 * for canvas zoom, which scales the element without changing its layout.
 */
export function popupAnchorFor(rootEl: HTMLElement, view: EditorView, pos: number | null): EditorPopupAnchor | null {
  const coords = pos === null ? null : view.coordsAtPos(pos);
  if (!coords) return null;
  const rootRect = rootEl.getBoundingClientRect();
  const scale = rootEl.offsetWidth > 0 ? rootRect.width / rootEl.offsetWidth : 1;
  const scrollContainer = rootEl.closest<HTMLElement>(".wiki-canvas-node-content") ?? rootEl;
  const visibleBottom = Math.min(
    window.innerHeight - 72,
    scrollContainer.getBoundingClientRect().bottom,
  );
  const above = coords.bottom + 140 > visibleBottom;
  const maxLeft = Math.max(8, rootEl.offsetWidth - 200);
  const local = (value: number) => (value - rootRect.left) / (scale || 1);
  return {
    left: Math.min(maxLeft, Math.max(8, local(coords.left))),
    top: Math.max(
      36,
      above ? (coords.top - rootRect.top) / (scale || 1) - 4 : (coords.bottom - rootRect.top) / (scale || 1) + 4,
    ),
    above,
  };
}
