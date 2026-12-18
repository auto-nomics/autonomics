/**
 * A Monaco theme that follows the application's CSS design tokens.
 *
 * Editor chrome (background, text, selection, widgets, borders) and the
 * structural syntax colours are read from the `--*` custom properties on
 * `<html>` each time the theme is applied, so switching light/dark or
 * restyling the tokens restyles every Monaco editor with it.
 */
import * as React from "react";
import * as monaco from "monaco-editor";
import { getMonacoPreferences } from "./monaco-preferences";

export const MONACO_SYSTEM_THEME = "app-system";

/** Editor colours mapped to the design tokens of the same meaning. */
const CHROME: Array<[string, string]> = [
  ["editor.background", "--background"],
  ["editor.foreground", "--foreground"],
  ["editorGutter.background", "--background"],
  ["editorLineNumber.foreground", "--muted-foreground"],
  ["editorLineNumber.activeForeground", "--foreground"],
  ["editorCursor.foreground", "--foreground"],
  ["editor.selectionBackground", "--accent"],
  ["editor.inactiveSelectionBackground", "--accent"],
  ["editor.lineHighlightBackground", "--muted"],
  ["editorIndentGuide.background1", "--border"],
  ["editorIndentGuide.activeBackground1", "--muted-foreground"],
  ["editorWidget.background", "--popover"],
  ["editorWidget.foreground", "--popover-foreground"],
  ["editorWidget.border", "--border"],
  ["editorSuggestWidget.background", "--popover"],
  ["editorSuggestWidget.foreground", "--popover-foreground"],
  ["editorSuggestWidget.border", "--border"],
  ["editorSuggestWidget.selectedBackground", "--accent"],
  ["editorSuggestWidget.hoverBackground", "--muted"],
  ["editorHoverWidget.background", "--popover"],
  ["editorHoverWidget.foreground", "--popover-foreground"],
  ["editorHoverWidget.border", "--border"],
  ["editorBracketMatch.background", "--accent"],
  ["editorBracketMatch.border", "--ring"],
  ["scrollbarSlider.background", "--muted-foreground"],
  ["scrollbarSlider.hoverBackground", "--muted-foreground"],
  ["scrollbarSlider.activeBackground", "--muted-foreground"],
];

const FALLBACK = { light: "#24292f", dark: "#e6edf3" };

/**
 * Syntax token colours. Structural tokens follow the design tokens; the few
 * hues the design system does not define (strings, numbers, citation keys) come
 * from a light/dark pair so they stay readable on both backgrounds.
 */
function rules(
  css: (token: string, fallback: string) => string,
  dark: boolean,
): monaco.editor.ITokenThemeRule[] {
  const hue = (light: string, night: string) => (dark ? night : light);
  return [
    { token: "", foreground: css("--foreground", dark ? FALLBACK.dark : FALLBACK.light) },
    { token: "comment", foreground: css("--muted-foreground", "#57606a"), fontStyle: "italic" },
    { token: "keyword", foreground: css("--primary", "#0969da") },
    { token: "storage.type", foreground: hue("#0550ae", "#79c0ff") },
    { token: "type", foreground: hue("#0550ae", "#79c0ff") },
    { token: "type.identifier", foreground: hue("#0550ae", "#79c0ff") },
    { token: "function", foreground: hue("#8250df", "#d2a8ff") },
    { token: "string", foreground: hue("#0a3069", "#7ee787") },
    { token: "number", foreground: hue("#0550ae", "#79c0ff") },
    { token: "regexp", foreground: hue("#0a3069", "#7ee787") },
    { token: "tag", foreground: css("--primary", "#0969da") },
    { token: "attribute.name", foreground: hue("#0550ae", "#79c0ff") },
    { token: "attribute.value", foreground: hue("#0a3069", "#7ee787") },
    { token: "delimiter", foreground: css("--muted-foreground", "#57606a") },
    // LaTeX citations: the `\cite` command, and the keys inside its braces.
    { token: "keyword.cite", foreground: css("--primary", "#0969da") },
    { token: "string.cite.key", foreground: hue("#8250df", "#d2a8ff") },
    { token: "delimiter.cite", foreground: css("--muted-foreground", "#57606a") },
  ];
}

/**
 * Read a CSS colour as `#rrggbb`, the only form Monaco accepts. Token values
 * are hex already; anything else (rgb(), oklch(), …) is resolved through a
 * 1×1 canvas.
 */
function hexColor(value: string, fallback: string): string {
  const text = value.trim();
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i.exec(text);
  if (hex) {
    const digits = hex[1];
    const full =
      digits.length === 3
        ? [...digits].map((digit) => digit + digit).join("")
        : digits;
    return `#${full.slice(0, 6)}`;
  }
  if (!text) return fallback;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 1;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return fallback;
    context.clearRect(0, 0, 1, 1);
    context.fillStyle = text;
    context.fillRect(0, 0, 1, 1);
    const [red, green, blue, alpha] = context.getImageData(0, 0, 1, 1).data;
    if (alpha === 0) return fallback;
    return `#${[red, green, blue].map((part) => part.toString(16).padStart(2, "0")).join("")}`;
  } catch {
    return fallback;
  }
}

/** Define the theme from the current token values and make it active. */
export function applyMonacoSystemTheme(): void {
  const computed = getComputedStyle(document.documentElement);
  const dark = document.documentElement.classList.contains("dark");
  const css = (token: string, fallback: string) =>
    hexColor(computed.getPropertyValue(token).trim(), fallback);
  const text = css("--foreground", dark ? FALLBACK.dark : FALLBACK.light);
  const colors: Record<string, string> = {
    "editor.foreground": text,
    "editorWidget.foreground": css("--popover-foreground", text),
    "editorSuggestWidget.foreground": css("--popover-foreground", text),
    "editorHoverWidget.foreground": css("--popover-foreground", text),
    "editorCursor.foreground": text,
  };
  for (const [name, token] of CHROME) {
    const isForeground = name.endsWith("foreground") || name.endsWith("Foreground");
    colors[name] = css(token, isForeground ? text : dark ? "#1f2328" : "#ffffff");
  }
  monaco.editor.defineTheme(MONACO_SYSTEM_THEME, {
    base: dark ? "vs-dark" : "vs",
    inherit: true,
    rules: rules(css, dark),
    colors,
  });
  monaco.editor.setTheme(getMonacoPreferences().theme ?? MONACO_SYSTEM_THEME);
}

/** Apply the theme now and again whenever `dark` changes. */
export function useMonacoSystemTheme(dark: boolean): void {
  React.useEffect(() => {
    applyMonacoSystemTheme();
  }, [dark]);
}

/** The page font, so editor text matches the rest of the interface. */
export function systemFontFamily(): string {
  const family = getComputedStyle(document.documentElement)
    .getPropertyValue("--font-sans")
    .trim();
  return family || getComputedStyle(document.body).fontFamily;
}

/**
 * Re-apply when the tokens change for a reason other than a light/dark flip
 * (an accent setting, custom CSS). Returns the stop function.
 */
export function watchMonacoSystemTheme(): () => void {
  const observer = new MutationObserver(() => applyMonacoSystemTheme());
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["class", "style"],
  });
  return () => observer.disconnect();
}
