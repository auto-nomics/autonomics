import { useEffect, useSyncExternalStore } from "react";
import { gatewayRequest } from "@/gateway";

export type WikiViewMode = "canvas" | "tiling";
export type WikiTilingPreset = "bsp" | "master-stack";
export type WikiEditingMode = "ir" | "sv";

export type WikiPreferences = {
  default_view_mode: WikiViewMode;
  default_tiling_preset: WikiTilingPreset;
  snap_to_grid: boolean;
  snap_to_objects: boolean;
  default_readonly: boolean;
  editing_mode: WikiEditingMode;
  chinese_bracket_conversion: boolean;
  show_outline_by_default: boolean;
  spellcheck: boolean;
  wikilink_hover_preview: boolean;
  show_properties_by_default: boolean;
};

export const DEFAULT_WIKI_PREFERENCES: WikiPreferences = {
  default_view_mode: "canvas",
  default_tiling_preset: "bsp",
  snap_to_grid: true,
  snap_to_objects: true,
  default_readonly: false,
  editing_mode: "ir",
  chinese_bracket_conversion: true,
  show_outline_by_default: false,
  spellcheck: false,
  wikilink_hover_preview: true,
  show_properties_by_default: true,
};

const CACHE_KEY = "autonomics.wiki.preferences";
const LEGACY_EDITING_MODE_KEY = "autonomics.wiki.editingMode";
const LEGACY_PROPS_OPEN_KEY = "autonomics:wiki-sidebar-props-open";

type ConfigSectionResponse = {
  namespace: string;
  restart_required: boolean;
  values: Record<string, unknown>;
};

function sanitize(raw: Record<string, unknown> | null | undefined): WikiPreferences {
  const src = raw ?? {};
  const default_view_mode: WikiViewMode =
    src.default_view_mode === "tiling" ? "tiling" : "canvas";
  const default_tiling_preset: WikiTilingPreset =
    src.default_tiling_preset === "master-stack" ? "master-stack" : "bsp";
  const editing_mode: WikiEditingMode =
    src.editing_mode === "sv" ? "sv" : "ir";
  const bool = (key: keyof WikiPreferences, fallback: boolean) =>
    typeof src[key] === "boolean" ? (src[key] as boolean) : fallback;

  return {
    default_view_mode,
    default_tiling_preset,
    snap_to_grid: bool("snap_to_grid", DEFAULT_WIKI_PREFERENCES.snap_to_grid),
    snap_to_objects: bool("snap_to_objects", DEFAULT_WIKI_PREFERENCES.snap_to_objects),
    default_readonly: bool("default_readonly", DEFAULT_WIKI_PREFERENCES.default_readonly),
    editing_mode,
    chinese_bracket_conversion: bool(
      "chinese_bracket_conversion",
      DEFAULT_WIKI_PREFERENCES.chinese_bracket_conversion,
    ),
    show_outline_by_default: bool(
      "show_outline_by_default",
      DEFAULT_WIKI_PREFERENCES.show_outline_by_default,
    ),
    spellcheck: bool("spellcheck", DEFAULT_WIKI_PREFERENCES.spellcheck),
    wikilink_hover_preview: bool(
      "wikilink_hover_preview",
      DEFAULT_WIKI_PREFERENCES.wikilink_hover_preview,
    ),
    show_properties_by_default: bool(
      "show_properties_by_default",
      DEFAULT_WIKI_PREFERENCES.show_properties_by_default,
    ),
  };
}

function readCachedPreferences(): WikiPreferences {
  try {
    const raw = window.localStorage.getItem(CACHE_KEY);
    if (raw) {
      return sanitize(JSON.parse(raw) as Record<string, unknown>);
    }
    const legacy: Record<string, unknown> = {};
    const legacyMode = window.localStorage.getItem(LEGACY_EDITING_MODE_KEY);
    if (legacyMode === "sv" || legacyMode === "ir") {
      legacy.editing_mode = legacyMode;
    }
    const legacyProps = window.localStorage.getItem(LEGACY_PROPS_OPEN_KEY);
    if (legacyProps === "false") {
      legacy.show_properties_by_default = false;
    }
    return sanitize(legacy);
  } catch {
    return DEFAULT_WIKI_PREFERENCES;
  }
}

function writeCachedPreferences(prefs: WikiPreferences) {
  try {
    window.localStorage.setItem(CACHE_KEY, JSON.stringify(prefs));
    window.localStorage.setItem(LEGACY_EDITING_MODE_KEY, prefs.editing_mode);
    window.localStorage.setItem(
      LEGACY_PROPS_OPEN_KEY,
      String(prefs.show_properties_by_default),
    );
  } catch {
    // ignore storage errors
  }
}

let currentPreferences: WikiPreferences =
  typeof window !== "undefined" ? readCachedPreferences() : DEFAULT_WIKI_PREFERENCES;
let loadedFromServer = false;
let inFlightLoad: Promise<WikiPreferences> | null = null;
const listeners = new Set<() => void>();

function setPreferences(next: WikiPreferences) {
  currentPreferences = next;
  if (typeof window !== "undefined") {
    writeCachedPreferences(next);
  }
  for (const listener of listeners) {
    listener();
  }
}

export function getWikiPreferences(): WikiPreferences {
  return currentPreferences;
}

export function subscribeWikiPreferences(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export async function loadWikiPreferences(force = false): Promise<WikiPreferences> {
  if (!force && loadedFromServer) return currentPreferences;
  if (!force && inFlightLoad) return inFlightLoad;
  const run = (async () => {
    try {
      const response = (await gatewayRequest(
        "GET",
        "/config/wiki.preferences",
      )) as ConfigSectionResponse;
      const next = sanitize(response.values);
      loadedFromServer = true;
      setPreferences(next);
      return next;
    } finally {
      inFlightLoad = null;
    }
  })();
  inFlightLoad = run;
  return run;
}

export async function updateWikiPreferences(
  patch: Partial<WikiPreferences>,
): Promise<WikiPreferences> {
  const previous = currentPreferences;
  const optimistic = sanitize({ ...previous, ...patch });
  setPreferences(optimistic);
  try {
    await gatewayRequest("PUT", "/config/wiki.preferences", patch);
    loadedFromServer = true;
    return optimistic;
  } catch (cause) {
    setPreferences(previous);
    throw cause;
  }
}

export async function resetWikiPreferences(): Promise<WikiPreferences> {
  const previous = currentPreferences;
  setPreferences(DEFAULT_WIKI_PREFERENCES);
  try {
    const nullPatch: Record<string, null> = {};
    for (const key of Object.keys(DEFAULT_WIKI_PREFERENCES)) {
      nullPatch[key] = null;
    }
    await gatewayRequest("PUT", "/config/wiki.preferences", nullPatch);
    loadedFromServer = true;
    return DEFAULT_WIKI_PREFERENCES;
  } catch (cause) {
    setPreferences(previous);
    throw cause;
  }
}

export function useWikiPreferences(): WikiPreferences {
  const prefs = useSyncExternalStore(
    subscribeWikiPreferences,
    getWikiPreferences,
    () => DEFAULT_WIKI_PREFERENCES,
  );
  useEffect(() => {
    void loadWikiPreferences().catch(() => {
      // Fall back to cached/default preferences when offline.
    });
  }, []);
  return prefs;
}
