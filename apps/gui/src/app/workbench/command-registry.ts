/**
 * Command registry + unified palette state: the single hub behind the
 * unified search & command palette (Ctrl+K / Ctrl+Shift+P). Owners
 * (shell, dialogs, editor kinds) register/revoke command groups on mount;
 * the palette merges them with static shell commands, open tabs, and
 * knowledge-base search.
 */

import { useSyncExternalStore } from "react";
import type { LucideIcon } from "lucide-react";

export type WorkbenchCommand = {
  id: string;
  title: string;
  /** Optional short subtitle shown beside or below the command title. */
  description?: string;
  /** Short group label, shown as a subtle badge in the palette. */
  category?: string;
  keywords?: string;
  /** Display-only keybinding chip, e.g. "Ctrl + Shift + P". */
  shortcut?: string;
  /** Optional leading icon override; falls back to category icon. */
  icon?: LucideIcon;
  run: () => void;
};

const owners = new Map<string, WorkbenchCommand[]>();
const listeners = new Set<() => void>();
let version = 0;
// Cached merge so `allCommands()` returns a stable reference between
// mutations — useSyncExternalStore requires an invariant getSnapshot.
let cachedCommands: WorkbenchCommand[] = [];
let cachedVersion = -1;

function emit() {
  version += 1;
  for (const listener of listeners) listener();
}

export function registerCommands(owner: string, commands: WorkbenchCommand[]): () => void {
  owners.set(owner, commands);
  emit();
  return () => {
    owners.delete(owner);
    emit();
  };
}

/** Merged command list; order is owner registration order (stable). */
export function allCommands(): WorkbenchCommand[] {
  if (cachedVersion !== version) {
    const merged: WorkbenchCommand[] = [];
    for (const commands of owners.values()) merged.push(...commands);
    cachedCommands = merged;
    cachedVersion = version;
  }
  return cachedCommands;
}

export function subscribeCommands(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function getCommandsVersion(): number {
  return version;
}

/** `useSyncExternalStore`-compatible snapshot: the version counter keeps the
 *  identity stable across unrelated renders and changes only on edits. */
export function useAllCommands(): WorkbenchCommand[] {
  return useSyncExternalStore(subscribeCommands, allCommands, allCommands);
}

// ---------------------------------------------------------------------------
// Palette visibility (module store; opened from keybindings and the
// title-bar command center)
// ---------------------------------------------------------------------------

export type PaletteMode = "all" | "commands" | "wiki" | "tabs" | "agents" | "literature" | "acp";

let palette: { open: boolean; mode: PaletteMode } = { open: false, mode: "all" };
const paletteListeners = new Set<() => void>();

export function subscribePalette(listener: () => void): () => void {
  paletteListeners.add(listener);
  return () => paletteListeners.delete(listener);
}

export function getPaletteSnapshot(): { open: boolean; mode: PaletteMode } {
  return palette;
}

export function usePaletteState(): { open: boolean; mode: PaletteMode } {
  return useSyncExternalStore(subscribePalette, getPaletteSnapshot);
}

export function openPalette(mode: PaletteMode = "all"): void {
  palette = { open: true, mode };
  for (const listener of paletteListeners) listener();
}

export function togglePalette(mode: PaletteMode = "all"): void {
  if (palette.open && palette.mode === mode) {
    closePalette();
    return;
  }
  openPalette(mode);
}

export function closePalette(): void {
  if (!palette.open) return;
  palette = { open: false, mode: palette.mode };
  for (const listener of paletteListeners) listener();
}
