/**
 * Visual-viewport tracking for mobile browsers.
 *
 * - `--app-height` follows `visualViewport.height`, so the app shell shrinks
 *   above the on-screen keyboard on browsers that overlay it (iOS Safari)
 *   instead of letting the keyboard cover the composer or editor. Browsers
 *   honouring `interactive-widget=resizes-content` (Chromium) already resize
 *   the layout viewport; the variable then simply matches `100dvh`.
 * - `data-keyboard-open` on <html> marks an open virtual keyboard (an
 *   editable element is focused and the visual viewport lost a keyboard's
 *   worth of height), so mobile chrome such as the bottom navigation can
 *   step aside, the way native apps hide their tab bar while typing.
 */

import { useSyncExternalStore } from "react";

const KEYBOARD_THRESHOLD = 150;

let keyboardOpen = false;
const listeners = new Set<() => void>();

function editableFocused(): boolean {
  const element = document.activeElement;
  if (!(element instanceof HTMLElement)) return false;
  if (element.isContentEditable) return true;
  if (element instanceof HTMLTextAreaElement) return !element.readOnly;
  if (element instanceof HTMLInputElement) {
    return !element.readOnly && !["button", "checkbox", "radio", "range", "color", "file", "submit", "reset", "image"].includes(element.type);
  }
  return false;
}

export function initViewport(): void {
  if (typeof window === "undefined" || !window.visualViewport) return;
  const viewport = window.visualViewport;
  const root = document.documentElement;
  // Largest height seen at the current width: the keyboard-free baseline.
  let baseline = Math.max(window.innerHeight, viewport.height);
  let baselineWidth = window.innerWidth;

  const update = () => {
    if (window.innerWidth !== baselineWidth) {
      baselineWidth = window.innerWidth;
      baseline = Math.max(window.innerHeight, viewport.height);
    }
    if (!editableFocused()) baseline = Math.max(baseline, window.innerHeight, viewport.height);
    const height = Math.round(viewport.height);
    root.style.setProperty("--app-height", `${height}px`);
    const next = editableFocused() && baseline - height > KEYBOARD_THRESHOLD;
    if (next !== keyboardOpen) {
      keyboardOpen = next;
      if (next) root.dataset.keyboardOpen = "";
      else delete root.dataset.keyboardOpen;
      for (const listener of listeners) listener();
    }
    // iOS scrolls the (fixed-height) document to reveal a focused field;
    // pin it so the shell stays aligned with the visual viewport.
    if (window.scrollY !== 0 && root.scrollHeight <= window.innerHeight + 1) window.scrollTo(0, 0);
  };

  viewport.addEventListener("resize", update);
  viewport.addEventListener("scroll", update);
  window.addEventListener("orientationchange", () => requestAnimationFrame(update));
  document.addEventListener("focusin", () => requestAnimationFrame(update));
  document.addEventListener("focusout", () => setTimeout(update, 50));
  update();
}

export function useKeyboardOpen(): boolean {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    () => keyboardOpen,
    () => false,
  );
}
