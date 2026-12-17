import { HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import type { Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { tags } from "@lezer/highlight";

/**
 * Native theme wired directly to the application's CSS custom properties
 * (GitHub Light & GitHub Dark palettes in app.css). Zero hardcoded theme
 * overrides or injected <style> sheets.
 */
export const wikiEditorBaseTheme = EditorView.theme({
  "&": {
    color: "var(--foreground)",
    backgroundColor: "transparent",
    fontSize: "0.875rem",
    lineHeight: "1.65",
    fontFamily: "inherit",
    height: "auto",
  },
  "&.cm-focused": {
    outline: "none",
  },
  ".cm-scroller": {
    fontFamily: "inherit",
    lineHeight: "1.65",
    overflow: "visible",
  },
  ".cm-content": {
    caretColor: "var(--primary)",
    padding: "16px max(48px, calc((100% - 768px) / 2))",
    minHeight: "220px",
    flexGrow: "1",
  },
  ".cm-line": {
    padding: "1px 0",
  },
  ".cm-cursor, .cm-dropCursor": {
    borderLeftColor: "var(--primary)",
    borderLeftWidth: "2px",
  },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
    backgroundColor: "color-mix(in oklab, var(--primary) 24%, transparent)",
  },
  ".cm-activeLine": {
    backgroundColor: "color-mix(in oklab, var(--foreground) 3%, transparent)",
    borderRadius: "3px",
  },
  ".cm-placeholder": {
    color: "var(--muted-foreground)",
    opacity: "0.72",
  },
  ".cm-gutters": {
    display: "none",
  },
});

export const wikiSourceModeTheme = EditorView.theme({
  "&": {
    fontFamily: 'ui-monospace, "JetBrains Mono", "Fira Code", monospace',
    fontSize: "0.84rem",
    lineHeight: "1.65",
  },
  ".cm-scroller": {
    fontFamily: 'ui-monospace, "JetBrains Mono", "Fira Code", monospace',
  },
  ".cm-content": {
    padding: "16px max(40px, calc((100% - 768px) / 2))",
  },
});

const lightHighlight = HighlightStyle.define([
  { tag: tags.heading1, color: "var(--md-h1-color)", fontWeight: "600" },
  { tag: tags.heading2, color: "var(--md-h2-color)", fontWeight: "600" },
  { tag: tags.heading3, color: "var(--md-h3-color)", fontWeight: "600" },
  { tag: tags.heading4, color: "var(--md-h4-color)", fontWeight: "600" },
  { tag: tags.heading5, color: "var(--md-h5-color)", fontWeight: "600" },
  { tag: tags.heading6, color: "var(--md-h6-color)", fontWeight: "600" },
  { tag: tags.strong, fontWeight: "600" },
  { tag: tags.emphasis, fontStyle: "italic" },
  { tag: tags.strikethrough, textDecoration: "line-through", color: "var(--muted-foreground)" },
  { tag: tags.link, color: "var(--primary)", textDecoration: "underline" },
  { tag: tags.url, color: "var(--muted-foreground)" },
  { tag: tags.quote, color: "var(--muted-foreground)" },
  { tag: tags.processingInstruction, color: "var(--muted-foreground)" },
  { tag: tags.meta, color: "var(--muted-foreground)" },
  { tag: tags.monospace, fontFamily: 'ui-monospace, "JetBrains Mono", "Fira Code", monospace' },
  // Code syntax highlighting (GitHub Light)
  { tag: [tags.keyword, tags.operatorKeyword, tags.controlKeyword, tags.moduleKeyword], color: "#cf222e" },
  { tag: [tags.string, tags.special(tags.string), tags.regexp], color: "#0a3069" },
  { tag: [tags.number, tags.bool, tags.atom, tags.null], color: "#0550ae" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], color: "#6e7781", fontStyle: "italic" },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName)], color: "#8250df" },
  { tag: [tags.typeName, tags.className, tags.definition(tags.typeName)], color: "#953800" },
  { tag: [tags.propertyName, tags.attributeName], color: "#0550ae" },
  { tag: [tags.tagName], color: "#116329" },
  { tag: [tags.operator, tags.punctuation], color: "#57606a" },
]);

const darkHighlight = HighlightStyle.define([
  { tag: tags.heading1, color: "var(--md-h1-color)", fontWeight: "600" },
  { tag: tags.heading2, color: "var(--md-h2-color)", fontWeight: "600" },
  { tag: tags.heading3, color: "var(--md-h3-color)", fontWeight: "600" },
  { tag: tags.heading4, color: "var(--md-h4-color)", fontWeight: "600" },
  { tag: tags.heading5, color: "var(--md-h5-color)", fontWeight: "600" },
  { tag: tags.heading6, color: "var(--md-h6-color)", fontWeight: "600" },
  { tag: tags.strong, fontWeight: "600" },
  { tag: tags.emphasis, fontStyle: "italic" },
  { tag: tags.strikethrough, textDecoration: "line-through", color: "var(--muted-foreground)" },
  { tag: tags.link, color: "var(--primary)", textDecoration: "underline" },
  { tag: tags.url, color: "var(--muted-foreground)" },
  { tag: tags.quote, color: "var(--muted-foreground)" },
  { tag: tags.processingInstruction, color: "var(--muted-foreground)" },
  { tag: tags.meta, color: "var(--muted-foreground)" },
  { tag: tags.monospace, fontFamily: 'ui-monospace, "JetBrains Mono", "Fira Code", monospace' },
  // Code syntax highlighting (GitHub Dark)
  { tag: [tags.keyword, tags.operatorKeyword, tags.controlKeyword, tags.moduleKeyword], color: "#ff7b72" },
  { tag: [tags.string, tags.special(tags.string), tags.regexp], color: "#a5d6ff" },
  { tag: [tags.number, tags.bool, tags.atom, tags.null], color: "#79c0ff" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], color: "#8b949e", fontStyle: "italic" },
  { tag: [tags.function(tags.variableName), tags.function(tags.propertyName)], color: "#d2a8ff" },
  { tag: [tags.typeName, tags.className, tags.definition(tags.typeName)], color: "#ffa657" },
  { tag: [tags.propertyName, tags.attributeName], color: "#79c0ff" },
  { tag: [tags.tagName], color: "#7ee787" },
  { tag: [tags.operator, tags.punctuation], color: "#8b949e" },
]);

export function wikiSyntaxTheme(dark: boolean): Extension {
  return [
    EditorView.theme({}, { dark }),
    syntaxHighlighting(dark ? darkHighlight : lightHighlight),
  ];
}
