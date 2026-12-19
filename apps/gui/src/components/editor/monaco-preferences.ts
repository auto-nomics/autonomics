import * as monaco from "monaco-editor";
import "./monaco-latex";

export type MonacoPreferences = monaco.editor.IStandaloneEditorConstructionOptions & {
  indentSize?: number | "tabSize";
};

export const MONACO_THEMES = ["app-system", "vs", "vs-dark", "hc-light", "hc-black"] as const;
export const MONACO_DEFAULT_OPTIONS = {
  automaticLayout: true,
  occurrencesHighlight: "off",
  minimap: { enabled: false },
  scrollBeyondLastLine: false,
  padding: { top: 12, bottom: 12 },
  tabSize: 4,
  indentSize: "tabSize",
  insertSpaces: true,
  detectIndentation: true,
  trimAutoWhitespace: true,
  largeFileOptimizations: true,
  autoDetectHighContrast: true,
  wordBasedSuggestions: "matchingDocuments",
  wordBasedSuggestionsOnlySameLanguage: false,
  "semanticHighlighting.enabled": "configuredByTheme",
  stablePeek: false,
  maxTokenizationLineLength: 20000,
} satisfies MonacoPreferences;

const STORAGE_KEY = "autonomics.monaco.options";
const managed = new Set(["model", "value", "readOnly", "domReadOnly", "ariaLabel",
  "ariaContainerElement", "overflowWidgetsDomNode", "inDiffEditor"]);
const modelOptions = ["tabSize", "indentSize", "insertSpaces", "detectIndentation", "trimAutoWhitespace", "largeFileOptimizations",
  "wordBasedSuggestions", "wordBasedSuggestionsOnlySameLanguage", "semanticHighlighting.enabled", "stablePeek",
  "maxTokenizationLineLength"];
const monacoOptionNames = Array.from(new Set([
  ...Object.values(monaco.editor.EditorOptions).map(({ name }) => name),
  ...modelOptions, "theme", "autoDetectHighContrast", "language", "dimension", "accessibilityHelpUrl",
])).filter((name) => !name.startsWith("_") && !managed.has(name)).sort();
const supported = new Set(monacoOptionNames);

type MonacoPreferencesError = { code: "json" | "object" | "managed" | "unsupported" | "value"; option?: string };

function parseMonacoPreferences(json: string): { options: MonacoPreferences } | { error: MonacoPreferencesError } {
  let data: unknown;
  try {
    data = JSON.parse(json, (key, value: unknown) => {
      if (["__proto__", "constructor", "prototype", "hasOwnProperty"].includes(key)) {
        throw new Error(key);
      }
      if (typeof value === "number" && !Number.isFinite(value)) throw new Error(key);
      return value;
    });
  } catch {
    return { error: { code: "json" } };
  }
  if (!data || typeof data !== "object" || Array.isArray(data)) return { error: { code: "object" } };
  for (const [option, value] of Object.entries(data)) {
    if (managed.has(option)) return { error: { code: "managed", option } };
    if (!supported.has(option)) return { error: { code: "unsupported", option } };
    if (
      (option === "theme" && !MONACO_THEMES.some((theme) => theme === value)) ||
      (option === "language" && !monaco.languages.getLanguages().some(({ id }) => id === value)) ||
      (option === "tabSize" && (!Number.isInteger(value) || value < 1)) ||
      (option === "indentSize" && value !== "tabSize" && (!Number.isInteger(value) || value < 1)) ||
      (option === "dimension" && (!value || typeof value !== "object" ||
        !Number.isFinite(value.width) || !Number.isFinite(value.height) || value.width < 0 || value.height < 0)) ||
      (option === "accessibilityHelpUrl" && (typeof value !== "string" || !/^https?:\/\//i.test(value)))
    ) return { error: { code: "value", option } };
  }
  return { options: data as MonacoPreferences };
}

function loadOptions(): MonacoPreferences {
  try {
    const parsed = parseMonacoPreferences(localStorage.getItem(STORAGE_KEY) ?? "{}");
    if ("options" in parsed) return parsed.options;
  } catch { /* Browser storage can be unavailable. */ }
  return {};
}

let options = loadOptions();
const listeners = new Set<() => void>();

export function getMonacoPreferences(): MonacoPreferences {
  return options;
}

export function subscribeMonacoPreferences(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

function updateOptions(next: MonacoPreferences): void {
  options = next;
  for (const listener of listeners) listener();
}

export function saveMonacoPreferences(next: MonacoPreferences): boolean {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    return false;
  }
  updateOptions(next);
  return true;
}

if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.storageArea === localStorage && (event.key === STORAGE_KEY || event.key === null)) {
      updateOptions(loadOptions());
    }
  });
}
