// Port of Orca's use-native-chat-rail-list-open.ts.
// One owner for the long-chat list: hover timers, keyboard opening, the Escape latch and teardown.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";

export const RAIL_LIST_OPEN_MS = 200;
export const RAIL_LIST_CLOSE_MS = 150;

/** `hover` never holds focus or keys; `focus` is a dialog the reader is typing in. */
export type RailListMode = "hover" | "focus";

export type RailListOpen = {
  open: boolean;
  mode: RailListMode;
  /** The tick focus returns to; it stays sampled and is the rail's tab stop while focus is inside. */
  openerId: number | null;
  /** Bumped by every keyboard open, so an already-mounted panel still moves focus to its filter. */
  focusRequest: number;
  pointerEnter: (event: ReactPointerEvent) => void;
  pointerLeave: (event: ReactPointerEvent) => void;
  openFromKeyboard: (openerId: number | null) => void;
  /** Focus entered a hover-opened panel, as by clicking its filter. */
  promote: (openerId: number | null) => void;
  close: (reason: "escape" | "pick" | "blur") => void;
  /** The opener's message left the rail. */
  dropOpener: () => void;
};

type State = { open: boolean; mode: RailListMode; openerId: number | null; focusRequest: number };
const CLOSED: Pick<State, "open" | "mode" | "openerId"> = { open: false, mode: "hover", openerId: null };

export function useRailListOpen({
  enabled,
  railRef,
  panelRef,
}: {
  enabled: boolean;
  railRef: React.RefObject<HTMLElement | null>;
  panelRef: React.RefObject<HTMLElement | null>;
}): RailListOpen {
  const [state, setState] = useState<State>({ ...CLOSED, focusRequest: 0 });
  const openTimer = useRef<number | null>(null);
  const closeTimer = useRef<number | null>(null);
  const [latched, setLatched] = useState(false);
  // Teardown: hidden, cleared, narrow or short. Focus is the pane's to hand off.
  const [wasEnabled, setWasEnabled] = useState(enabled);
  if (wasEnabled !== enabled) {
    setWasEnabled(enabled);
    if (!enabled) {
      setState((current) => ({ ...current, ...CLOSED }));
      setLatched(false);
    }
  }
  const clearTimers = useCallback(() => {
    if (openTimer.current !== null) window.clearTimeout(openTimer.current);
    if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    openTimer.current = null;
    closeTimer.current = null;
  }, []);

  const shut = useCallback(() => {
    clearTimers();
    setState((current) =>
      current.open || current.openerId !== null ? { ...current, ...CLOSED } : current,
    );
  }, [clearTimers]);

  useLayoutEffect(() => (enabled ? clearTimers : undefined), [clearTimers, enabled]);

  // After Escape, hover stays closed until the pointer is seen outside the rail and list.
  useEffect(() => {
    if (!latched) return;
    const onMove = (event: PointerEvent) => {
      const target = event.target instanceof Node ? event.target : null;
      if (!railRef.current?.contains(target) && !panelRef.current?.contains(target)) setLatched(false);
    };
    document.addEventListener("pointermove", onMove, true);
    return () => document.removeEventListener("pointermove", onMove, true);
  }, [latched, panelRef, railRef]);

  const pointerEnter = useCallback(
    (event: ReactPointerEvent) => {
      if (!enabled || event.pointerType === "touch") return;
      if (closeTimer.current !== null) {
        window.clearTimeout(closeTimer.current);
        closeTimer.current = null;
      }
      if (latched || openTimer.current !== null) return;
      openTimer.current = window.setTimeout(() => {
        openTimer.current = null;
        setState((current) => (current.open ? current : { ...current, open: true, mode: "hover" }));
      }, RAIL_LIST_OPEN_MS);
    },
    [enabled, latched],
  );

  const pointerLeave = useCallback(
    (event: ReactPointerEvent) => {
      if (!enabled || event.pointerType === "touch") return;
      if (openTimer.current !== null) {
        window.clearTimeout(openTimer.current);
        openTimer.current = null;
      }
      // Focus mode belongs to the keyboard: only focus leaving closes it.
      if (state.mode === "focus" || closeTimer.current !== null) return;
      closeTimer.current = window.setTimeout(() => {
        closeTimer.current = null;
        setState((current) =>
          current.open && current.mode === "hover" ? { ...current, open: false, openerId: null } : current,
        );
      }, RAIL_LIST_CLOSE_MS);
    },
    [enabled, state.mode],
  );

  const openFromKeyboard = useCallback(
    (openerId: number | null) => {
      if (!enabled) return;
      clearTimers();
      setState((current) => ({ open: true, mode: "focus", openerId, focusRequest: current.focusRequest + 1 }));
    },
    [clearTimers, enabled],
  );

  const promote = useCallback(
    (openerId: number | null) => {
      clearTimers();
      setState((current) =>
        current.open && current.mode === "hover" ? { ...current, mode: "focus", openerId } : current,
      );
    },
    [clearTimers],
  );

  const close = useCallback(
    (reason: "escape" | "pick" | "blur") => {
      shut();
      if (reason === "escape") setLatched(true);
    },
    [shut],
  );

  const dropOpener = useCallback(() => {
    setState((current) => (current.openerId === null ? current : { ...current, openerId: null }));
  }, []);

  return { ...state, pointerEnter, pointerLeave, openFromKeyboard, promote, close, dropOpener };
}
