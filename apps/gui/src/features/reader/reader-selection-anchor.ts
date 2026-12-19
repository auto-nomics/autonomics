function lastSelectionRect(range: Range): DOMRect | null {
  if (!range.startContainer.isConnected || !range.endContainer.isConnected || range.collapsed) return null;
  return Array.from(range.getClientRects()).filter(rect => rect.width && rect.height).at(-1) ?? null;
}

export function readerSelectionAnchor(owner: HTMLElement, range: Range) {
  const snapshot = range.cloneRange();
  const initial = lastSelectionRect(snapshot) ?? snapshot.getBoundingClientRect();
  const element = range.startContainer instanceof Element ? range.startContainer : range.startContainer.parentElement;
  const page = element?.closest<HTMLElement>(".reader-page-wrapper");
  const pageRect = page?.getBoundingClientRect();
  const number = page?.dataset.page;
  const viewport = element?.closest<HTMLElement>(".reader-page-area, .reader-reflow") ?? owner;
  const viewportRect = viewport.getBoundingClientRect();
  const left = initial.left - viewportRect.left + viewport.scrollLeft;
  const top = initial.top - viewportRect.top + viewport.scrollTop;
  return () => {
    if (!owner.isConnected) return null;
    const current = lastSelectionRect(snapshot);
    if (current) return current;
    // Virtualized pages can replace their text layers while a turn is running.
    // Project the last known selection geometry onto the recreated page.
    if (number && pageRect?.width && pageRect.height) {
      const bounds = owner.querySelector(`.reader-page-wrapper[data-page="${CSS.escape(number)}"]`)?.getBoundingClientRect();
      if (bounds?.width && bounds.height) {
        const sx = bounds.width / pageRect.width;
        const sy = bounds.height / pageRect.height;
        return new DOMRect(bounds.left + (initial.left - pageRect.left) * sx,
          bounds.top + (initial.top - pageRect.top) * sy, initial.width * sx, initial.height * sy);
      }
    }
    const bounds = viewport.getBoundingClientRect();
    return new DOMRect(bounds.left + left - viewport.scrollLeft, bounds.top + top - viewport.scrollTop,
      initial.width, initial.height);
  };
}
