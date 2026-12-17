// Port of Orca's use-native-chat-message-rail.ts, use-native-chat-rail-jump-landing.ts and
// native-chat-active-rail-item.ts, resolved against mounted message rows instead of
// virtualizer offsets.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { RAIL_MAX_TICKS, railTickCapacity, ROW_SELECTOR, type RailItem, type RailItems } from "./rail-items";

/** Compute the active tick after scrolling settles to avoid flickering position reports mid-scroll. */
export const RAIL_IDLE_MS = 120;
/** Hide the rail in narrow panes where its preview would cover the transcript. */
export const RAIL_MIN_WIDTH_PX = 512;
/** Within this distance of the end, the newest message owns the highlight. */
const FOLLOW_REARM_PX = 4;
/** A jump has landed once its row rests this close to where it was put. */
const ALIGN_ARRIVED_PX = 2;

export type MessageRailState = {
  /** Every prompt the rail knows, whether or not the transcript window mounts it. */
  items: readonly RailItem[];
  /** More prompts than the pane has ticks for: hovering the rail lists them instead of previewing one. */
  listMode: boolean;
  /** Ticks the list pane's height allows; longer threads are sampled down to this. */
  maxTicks: number;
  activeId: number | null;
  /** Light a tick now, ahead of the scroll that is taking the reader to it. */
  onActivate: (id: number) => void;
  visible: boolean;
  previewId: number | null;
  onPreview: (id: number | null) => void;
  focusId: number | null;
  /** Keep the focused item's tick mounted so arrow keys can reach unsampled messages. */
  onFocusItem: (id: number | null) => void;
  /** A tick whose row the transcript window is still mounting. */
  pendingId: number | null;
  /** Jump to a message, mounting it first when the transcript window left it out. */
  onSelect: (item: RailItem) => void;
};

function rowOf(element: HTMLElement, id: number): HTMLElement | null {
  return element.querySelector<HTMLElement>(`[data-transcript-message="${id}"]`);
}

export function useMessageRail({
  viewport,
  rail,
  mountedKey,
  onReveal,
}: {
  viewport: HTMLElement | null;
  rail: RailItems;
  /** Changes whenever the transcript window mounts a different set of rows. */
  mountedKey: unknown;
  /** Asks the owner to mount an item that the transcript window left out. */
  onReveal?: (id: number) => void;
}): MessageRailState {
  const [activeId, setActiveId] = useState<number | null>(null);
  const [wideEnough, setWideEnough] = useState(true);
  const [maxTicks, setMaxTicks] = useState(RAIL_MAX_TICKS);
  const [pendingId, setPendingId] = useState<number | null>(null);
  const [previewId, setPreviewId] = useState<number | null>(null);
  const [focusId, setFocusId] = useState<number | null>(null);

  // Read fresh arrays and nodes through refs so listeners and timers stay subscribed.
  const railRef = useRef(rail);
  railRef.current = rail;
  const viewportRef = useRef(viewport);
  viewportRef.current = viewport;
  // Keep a clicked tick lit at its settled row offset; clamped jumps cannot place the row at the fold.
  const clickedRef = useRef<{ id: number; offset: number | null } | null>(null);

  const readActiveId = useCallback(() => {
    const element = viewportRef.current;
    if (!element) return;
    const clicked = clickedRef.current;
    if (clicked !== null) {
      const row = rowOf(element, clicked.id);
      const top = row ? row.getBoundingClientRect().top - element.getBoundingClientRect().top : null;
      if (top !== null && top < element.clientHeight && top + row!.offsetHeight > 0) {
        clicked.offset ??= top;
        if (Math.abs(top - clicked.offset) <= ALIGN_ARRIVED_PX) return;
      }
      clickedRef.current = null;
    }
    const { items, ownerOf } = railRef.current;
    setActiveId(() => {
      if (items.length === 0) return null;
      if (element.scrollHeight - element.clientHeight - element.scrollTop <= FOLLOW_REARM_PX) {
        return items[items.length - 1]!.id;
      }
      // The fold is the last mounted message row whose top has passed the top edge.
      let foldId: number | null = null;
      let foldTop = -Infinity;
      let firstId: number | null = null;
      let firstTop = Infinity;
      const edge = element.getBoundingClientRect().top;
      for (const row of element.querySelectorAll<HTMLElement>(ROW_SELECTOR)) {
        const id = Number(row.getAttribute("data-transcript-message"));
        const top = row.getBoundingClientRect().top - edge;
        if (top < firstTop) {
          firstTop = top;
          firstId = id;
        }
        if (top <= element.scrollTop && top >= foldTop) {
          foldTop = top;
          foldId = id;
        }
      }
      // Above all mounted rows, the nearest fold is the first mounted row's message.
      const ownerId = foldId ?? firstId;
      if (ownerId === null) return items[0]!.id;
      return items.some((item) => item.id === ownerId) ? ownerId : (ownerOf.get(ownerId) ?? items[0]!.id);
    });
  }, []);

  const idleTimerRef = useRef<number | null>(null);
  const scheduleRead = useCallback(() => {
    if (idleTimerRef.current !== null) window.clearTimeout(idleTimerRef.current);
    idleTimerRef.current = window.setTimeout(() => {
      idleTimerRef.current = null;
      readActiveId();
    }, RAIL_IDLE_MS);
  }, [readActiveId]);

  useEffect(() => {
    const element = viewport;
    if (!element) return;
    scheduleRead();
    element.addEventListener("scroll", scheduleRead, { passive: true });
    return () => {
      element.removeEventListener("scroll", scheduleRead);
      if (idleTimerRef.current !== null) {
        window.clearTimeout(idleTimerRef.current);
        idleTimerRef.current = null;
      }
    };
    // Per-render dependencies would cancel idle timers on streaming frames and prevent settlement.
  }, [scheduleRead, viewport]);

  // Prompt changes need a read without waiting for scroll; in-flight jumps wait until settled.
  useEffect(() => {
    if (clickedRef.current?.offset !== null) readActiveId();
  }, [rail.items, readActiveId]);

  // Measure only sizes the rail overlay.
  useLayoutEffect(() => {
    const element = viewport;
    if (!element || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      if (element.clientWidth <= 0 || element.clientHeight <= 0) return;
      setWideEnough(element.clientWidth >= RAIL_MIN_WIDTH_PX);
      setMaxTicks(railTickCapacity(element.clientHeight));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [viewport]);

  // Jumps that do not move the view fire no scroll event; schedule their landing read here.
  const onActivate = useCallback(
    (id: number) => {
      clickedRef.current = { id, offset: null };
      setActiveId(id);
      scheduleRead();
    },
    [scheduleRead],
  );

  /** Puts a row at the top edge and drops the owner's bottom pin, so streaming cannot undo the jump. */
  const land = useCallback((row: HTMLElement) => {
    const element = viewportRef.current!;
    const top = row.getBoundingClientRect().top - element.getBoundingClientRect().top;
    element.scrollTo({ top: Math.max(0, element.scrollTop + top) });
  }, []);

  const onSelect = useCallback(
    (item: RailItem) => {
      onActivate(item.id);
      const row = viewport ? rowOf(viewport, item.id) : null;
      if (row) {
        land(row);
        setPendingId(null);
      } else if (onReveal) {
        // Outside the transcript window: the owner mounts it, and the jump lands once its row is committed.
        onReveal(item.id);
        setPendingId(item.id);
      }
    },
    [onActivate, viewport, land, onReveal],
  );

  // Jumps that wait for a row land as soon as a commit mounts it.
  useLayoutEffect(() => {
    if (pendingId === null) return;
    const row = viewport ? rowOf(viewport, pendingId) : null;
    if (!row) return;
    land(row);
    setPendingId(null);
  }, [pendingId, mountedKey, viewport, land]);

  const { items } = rail;
  return useMemo(
    () => ({
      items,
      listMode: items.length > maxTicks,
      maxTicks,
      activeId,
      onActivate,
      visible: wideEnough && items.length > 0,
      previewId,
      onPreview: setPreviewId,
      focusId,
      onFocusItem: setFocusId,
      pendingId,
      onSelect,
    }),
    [items, maxTicks, activeId, onActivate, wideEnough, previewId, focusId, pendingId, onSelect],
  );
}
