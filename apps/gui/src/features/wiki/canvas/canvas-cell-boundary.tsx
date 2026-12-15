import type {
  KeyboardEvent as ReactKeyboardEvent,
  MouseEvent as ReactMouseEvent,
  PointerEvent as ReactPointerEvent,
  ReactNode,
} from "react";

const INTERACTIVE_DOUBLE_CLICK_SELECTOR =
  "a, button, input, textarea, select, option, summary, label, [role='button'], [role='menuitem'], [role='option'], [role='tab'], [role='slider'], [contenteditable], [data-wiki-visual-mount]";

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target instanceof HTMLElement && target.isContentEditable) return true;
  return Boolean(target.closest("input, textarea, select, [contenteditable=''], [contenteditable='true']"));
}

/**
 * Container-level event firewall isolating ANY cell's internal UI from the
 * surrounding 2D canvas shell (dragging, marquee selection, wheel zoom/pan,
 * canvas double-click note creation, context-menu suppression, and canvas
 * keyboard shortcuts).
 *
 * Because React synthetic events bubble along the React Fiber tree (including
 * out of Portals such as Dialog/Popover/Menu), isolating events right at this
 * single boundary protects every current and future cell kind automatically
 * without per-cell event hacks.
 */
export function CanvasCellBoundary({
  interactive,
  editing,
  readonly,
  isPanning = false,
  className,
  onRequestPan,
  onRequestEdit,
  children,
}: {
  /** True when the cell owns pointer/wheel/context-menu interaction (focused, editing, or fullscreen). */
  interactive: boolean;
  editing: boolean;
  readonly: boolean;
  isPanning?: boolean;
  className?: string;
  onRequestPan?: (e: ReactPointerEvent) => void;
  onRequestEdit?: () => void;
  children: ReactNode;
}) {
  const handlePointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!interactive) return;

    // Events originating from React Portals mounted outside this boundary (Dialog,
    // Popover, Select, Menu) must never leak to the canvas shell or start panning.
    if (e.target instanceof Node && !e.currentTarget.contains(e.target)) {
      e.stopPropagation();
      return;
    }

    // Allow explicit canvas pan gestures (middle/right drag or Space+drag outside inputs)
    // to hand off cleanly to the canvas camera when not actively editing.
    const isPanGesture =
      onRequestPan &&
      (e.button === 1 ||
        e.button === 2 ||
        (e.button === 0 && isPanning && !editing && !isEditableElement(e.target)));
    if (isPanGesture) {
      e.stopPropagation();
      onRequestPan(e);
      return;
    }

    // All other pointer interactions belong strictly to the cell's own UI.
    e.stopPropagation();
  };

  const handleClick = (e: ReactMouseEvent<HTMLDivElement>) => {
    if (!interactive) return;
    e.stopPropagation();
  };

  const handleDoubleClick = (e: ReactMouseEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (!onRequestEdit || editing || readonly) return;
    if (e.target instanceof Node && !e.currentTarget.contains(e.target)) return;
    if (e.target instanceof Element && e.target.closest(INTERACTIVE_DOUBLE_CLICK_SELECTOR)) {
      return;
    }
    onRequestEdit();
  };

  const handleContextMenu = (e: ReactMouseEvent<HTMLDivElement>) => {
    if (!interactive) return;
    // Allow the native context menu inside focused/editing/fullscreen cells
    // instead of letting the canvas wrapper suppress it.
    e.stopPropagation();
  };

  /**
   * Ctrl/Cmd+Enter on the cell itself (not on a button, link, or input inside it)
   * enters edit mode, as a double-click does.
   */
  const handleEnterEdit = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "Enter" || !(e.ctrlKey || e.metaKey) || e.shiftKey || e.altKey || e.repeat) return;
    if (!onRequestEdit || editing || readonly) return;
    if (!(e.target instanceof Element)) return;
    if (e.target !== e.currentTarget && e.target.closest(INTERACTIVE_DOUBLE_CLICK_SELECTOR)) return;
    e.preventDefault();
    e.stopPropagation();
    onRequestEdit();
  };

  const handleKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!interactive) return;
    handleEnterEdit(e);
    if (editing || isEditableElement(e.target)) {
      // Keep canvas shortcuts (Delete/Arrow/Space/Ctrl+A/Ctrl+Z) from hijacking
      // keyboard input inside any editing cell or interactive widget input.
      if (e.key !== "Escape") {
        e.stopPropagation();
      }
    }
  };

  return (
    <div
      data-canvas-cell-boundary=""
      data-canvas-interactive={interactive ? "true" : undefined}
      className={className}
      onPointerDown={handlePointerDown}
      onClick={handleClick}
      onDoubleClick={handleDoubleClick}
      onContextMenu={handleContextMenu}
      onKeyDown={handleKeyDown}
    >
      {children}
    </div>
  );
}
