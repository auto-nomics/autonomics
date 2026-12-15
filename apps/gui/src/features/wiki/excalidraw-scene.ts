/**
 * Excalidraw scene plumbing shared by the drawing cell's preview and editor:
 * hydrating stored or agent-written scenes, rendering vector previews, and
 * exporting. Pure browser code — nothing here talks to the gateway except
 * `getWikiExcalidraw`.
 */
import {
  convertToExcalidrawElements,
  exportToBlob,
  exportToSvg,
  restore,
  restoreElements,
  serializeAsJSON,
} from "@excalidraw/excalidraw";
import type { ExcalidrawElementSkeleton } from "@excalidraw/excalidraw/data/transform";
import type { ExcalidrawElement, NonDeleted } from "@excalidraw/excalidraw/element/types";
import type { AppState, BinaryFiles } from "@excalidraw/excalidraw/types";
import i18n from "@/i18n";
import { getWikiExcalidraw } from "./wiki-api";

export type Scene = {
  elements: readonly ExcalidrawElement[];
  appState: Partial<AppState>;
  files: BinaryFiles;
};

const LIGHT_PAPER = "#ffffff";
const DARK_PAPER = "#121212";

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** The paper a new drawing starts on, in the theme given. */
function paperOf(dark: boolean): Partial<AppState> {
  return { theme: dark ? "dark" : "light", viewBackgroundColor: dark ? DARK_PAPER : LIGHT_PAPER };
}

export function emptyScene(dark: boolean): Scene {
  return { elements: [], appState: paperOf(dark), files: {} };
}

const randomId = () => crypto.randomUUID().replace(/-/g, "").slice(0, 16);

function centerOf(element: RawElement): { x: number; y: number } {
  return { x: Number(element.x ?? 0) + Number(element.width ?? 0) / 2, y: Number(element.y ?? 0) + Number(element.height ?? 0) / 2 };
}

type RawElement = Record<string, unknown>;

/**
 * Fill in what an agent left out so `convertToExcalidrawElements` can hydrate
 * both official Excalidraw skeletons (`start: { id }`, `label: { text }`) and
 * shorthand agent scenes (`startBinding: { id }`, `start: { x, y }`).
 */
export function completeSkeleton(elements: readonly ExcalidrawElement[]): ExcalidrawElementSkeleton[] {
  const out = elements.map((element) => ({ ...element, id: element.id || randomId() })) as RawElement[];
  const byId = new Map(out.map((element) => [String(element.id), element]));
  for (const element of out) {
    if (element.type !== "arrow" && element.type !== "line") continue;
    const startBinding = isObject(element.startBinding) ? element.startBinding : null;
    const endBinding = isObject(element.endBinding) ? element.endBinding : null;
    const rawStart = isObject(element.start) ? element.start : null;
    const rawEnd = isObject(element.end) ? element.end : null;

    const startRefId =
      (typeof rawStart?.id === "string" && rawStart.id) ||
      (typeof startBinding?.elementId === "string" && startBinding.elementId) ||
      (typeof startBinding?.id === "string" && startBinding.id) ||
      "";
    const endRefId =
      (typeof rawEnd?.id === "string" && rawEnd.id) ||
      (typeof endBinding?.elementId === "string" && endBinding.elementId) ||
      (typeof endBinding?.id === "string" && endBinding.id) ||
      "";

    const startTarget = startRefId ? byId.get(startRefId) : undefined;
    const endTarget = endRefId ? byId.get(endRefId) : undefined;

    const startPoint =
      rawStart && typeof rawStart.x === "number" && typeof rawStart.y === "number"
        ? { x: rawStart.x, y: rawStart.y }
        : typeof element.x === "number" && typeof element.y === "number"
          ? { x: element.x, y: element.y }
          : startTarget
            ? centerOf(startTarget)
            : { x: 0, y: 0 };
    const endPoint =
      rawEnd && typeof rawEnd.x === "number" && typeof rawEnd.y === "number"
        ? { x: rawEnd.x, y: rawEnd.y }
        : endTarget
          ? centerOf(endTarget)
          : null;

    if (typeof element.x !== "number") element.x = startPoint.x;
    if (typeof element.y !== "number") element.y = startPoint.y;

    if (!Array.isArray(element.points) || element.points.length < 2) {
      const dx = endPoint ? endPoint.x - Number(element.x) : Number(element.width ?? 100);
      const dy = endPoint ? endPoint.y - Number(element.y) : Number(element.height ?? 0);
      element.width = dx;
      element.height = dy;
      element.points = [[0, 0], [dx, dy]];
    }

    if (element.type === "arrow") {
      if (startTarget) {
        element.start = { id: startRefId };
        delete element.startBinding;
      } else if (rawStart && !rawStart.id && !rawStart.type) {
        delete element.start;
      }
      if (endTarget) {
        element.end = { id: endRefId };
        delete element.endBinding;
      } else if (rawEnd && !rawEnd.id && !rawEnd.type) {
        delete element.end;
      }
    } else {
      delete element.start;
      delete element.end;
    }
  }
  return out as unknown as ExcalidrawElementSkeleton[];
}

/**
 * Bring the scene's fonts into the document. Exporting is the one public
 * call that loads them (and the preview exports anyway), so a throwaway
 * export without font inlining does it here. Without its fonts — offline,
 * or a family that is not shipped — text is measured with the fallback font.
 */
async function loadFonts(elements: readonly ExcalidrawElement[]): Promise<void> {
  await exportToSvg({
    elements: elements as NonDeleted<ExcalidrawElement>[],
    appState: { exportBackground: false, exportWithDarkMode: false, exportScale: 1, viewBackgroundColor: LIGHT_PAPER },
    files: {},
    exportPadding: 0,
    skipInliningFonts: true,
  }).catch(() => null);
}

/**
 * Turn stored JSON into a full scene. Editor scenes pass through; hand-written
 * scenes are completed, so an agent can write a few lines of JSON and get a
 * drawable, editable diagram. Text is measured with its fonts loaded, so
 * shapes wrap their labels the same way in the preview and in the editor.
 */
export async function loadScene(json: string): Promise<Scene> {
  let data: unknown;
  try {
    data = JSON.parse(json);
  } catch {
    throw new Error(i18n.t("wiki:drawing.notJson"));
  }
  const raw = (isObject(data) ? data : {}) as { elements?: unknown; appState?: unknown; files?: unknown };
  const source = (Array.isArray(raw.elements) ? raw.elements : []).filter(isObject) as ExcalidrawElement[];
  const appState: Partial<AppState> = isObject(raw.appState) ? { ...(raw.appState as Partial<AppState>) } : {};
  // JSON cannot carry a Map; drop `collaborators` so `restore` creates a fresh Map.
  delete (appState as Record<string, unknown>).collaborators;
  const files = (isObject(raw.files) ? raw.files : {}) as BinaryFiles;
  const whole = source.every((element) => element.version !== undefined && element.seed !== undefined);
  if (whole) {
    const scene = restore({ elements: source, appState, files }, null, null, { repairBindings: true });
    return { elements: scene.elements, appState: scene.appState, files: scene.files };
  }
  const hydrated = convertToExcalidrawElements(completeSkeleton(source), { regenerateIds: false });
  const scene = restore({ elements: hydrated, appState, files }, null, null, { repairBindings: true });
  // Hand-written text has no size yet; measure after loading local fonts.
  await loadFonts(scene.elements);
  const elements = restoreElements(scene.elements, null, { repairBindings: true, refreshDimensions: true });
  return { elements, appState: scene.appState, files: scene.files };
}

/** Only what the drawing needs to look the same when it is opened again. */
const SAVED_APP_STATE = [
  "theme",
  "viewBackgroundColor",
  "gridSize",
  "gridModeEnabled",
  "currentItemFontFamily",
  "currentItemFontSize",
  "currentItemStrokeColor",
  "currentItemBackgroundColor",
  "currentItemFillStyle",
  "currentItemRoughness",
  "currentItemOpacity",
  "currentItemRoundness",
  "currentItemTextAlign",
  "currentItemStartArrowhead",
  "currentItemEndArrowhead",
] as const satisfies readonly (keyof AppState)[];

export function pickSavedAppState(source: Partial<AppState>): Partial<AppState> {
  const appState: Partial<AppState> = { ...paperOf(sceneIsDark(source)) };
  for (const key of SAVED_APP_STATE) {
    const value = source[key];
    if (value !== undefined) (appState as Record<string, unknown>)[key] = value;
  }
  return appState;
}

export function serializeScene(scene: Scene): string {
  const appState = pickSavedAppState(scene.appState);
  // `"local"` keeps `files` (filtering out deleted ones) and strips deleted elements;
  // merging `appState` back preserves `theme` and tool defaults that Excalidraw omits.
  const payload = JSON.parse(
    serializeAsJSON(scene.elements as NonDeleted<ExcalidrawElement>[], appState, scene.files, "local"),
  ) as { appState?: Record<string, unknown> };
  payload.appState = { ...(payload.appState ?? {}), ...appState };
  return JSON.stringify(payload, null, 2);
}

export function sceneIsDark(appState: Partial<AppState>): boolean {
  const theme = appState.theme ?? (appState.viewBackgroundColor === DARK_PAPER ? "dark" : "light");
  return theme === "dark";
}

/** The visible words of a drawing, for the preview's caption and tooltips. */
export function sceneText(elements: readonly ExcalidrawElement[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const element of elements) {
    const text = "text" in element ? String(element.text ?? "").trim() : "";
    if ("isDeleted" in element && element.isDeleted) continue;
    if (text && !seen.has(text)) {
      seen.add(text);
      out.push(text);
    }
  }
  return out;
}

/** A standalone SVG of the scene, fonts and images inlined, on its own paper colour. */
export async function renderSceneSvg(scene: Scene): Promise<string> {
  const svg = await exportToSvg({
    elements: scene.elements.filter((e) => !e.isDeleted) as NonDeleted<ExcalidrawElement>[],
    appState: {
      exportBackground: true,
      exportScale: 1,
      exportWithDarkMode: sceneIsDark(scene.appState),
      viewBackgroundColor: scene.appState.viewBackgroundColor ?? LIGHT_PAPER,
      exportEmbedScene: false,
    } as Partial<AppState>,
    files: scene.files,
    exportPadding: 16,
  });
  return new XMLSerializer().serializeToString(svg);
}

export async function renderScenePng(scene: Scene, scale = 2): Promise<Blob> {
  return exportToBlob({
    elements: scene.elements.filter((e) => !e.isDeleted) as NonDeleted<ExcalidrawElement>[],
    appState: {
      exportBackground: true,
      exportScale: scale,
      exportWithDarkMode: sceneIsDark(scene.appState),
      viewBackgroundColor: scene.appState.viewBackgroundColor ?? LIGHT_PAPER,
    } as Partial<AppState>,
    files: scene.files,
    mimeType: "image/png",
    exportPadding: 16,
  });
}

export function downloadBlob(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function downloadText(text: string, filename: string, mime = "application/json;charset=utf-8"): void {
  downloadBlob(new Blob([text], { type: mime }), filename);
}

/** File stem of a drawing title: no path separators, control characters or the extension twice. */
export function drawingFilename(title: string): string {
  const stem = title.replace(/[\\/]/g, "-").replace(/[\u0000-\u001f]/g, "").trim().replace(/\.excalidraw$/i, "").trim();
  return `${stem || "drawing"}.excalidraw`;
}

export function drawingTitle(filename: string): string {
  return filename.replace(/\.excalidraw$/i, "") || "绘图";
}

export type DrawingPreview = { url: string; title: string; words: string[] };

// Previews are keyed by attachment: a revision is a new attachment, so an
// entry's URL never goes stale. The URL lives until its last view closes.
const previews = new Map<string, { users: number; promise: Promise<DrawingPreview> }>();

function renderPreview(entryId: string, attachmentId: string): Promise<DrawingPreview> {
  return getWikiExcalidraw(entryId, attachmentId)
    .then(async (data) => {
      const scene = await loadScene(data.source);
      const svg = await renderSceneSvg(scene);
      return {
        url: URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" })),
        title: drawingTitle(data.attachment.filename),
        words: sceneText(scene.elements),
      };
    })
    .catch((cause) => {
      throw new Error(`${drawingLoadFailed()}: ${String(cause)}`);
    });
}

function drawingLoadFailed(): string {
  return i18n.t("wiki:drawing.loadFailed");
}

export function acquireExcalidrawPreview(entryId: string, attachmentId: string): {
  promise: Promise<DrawingPreview>;
  release: () => void;
} {
  const key = `${entryId}/${attachmentId}`;
  let preview = previews.get(key);
  if (!preview) {
    preview = { users: 0, promise: renderPreview(entryId, attachmentId) };
    previews.set(key, preview);
  }
  preview.users++;
  const current = preview;
  return {
    promise: current.promise,
    release: () => {
      if (--current.users === 0) {
        previews.delete(key);
        void current.promise.then((result) => URL.revokeObjectURL(result.url), () => {});
      }
    },
  };
}
