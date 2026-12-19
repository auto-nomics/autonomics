import { clearEditorSelection, clearSelectionAssistant, setEditorSelection, sourceRange } from "@/features/context";
import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import * as monaco from "monaco-editor";
import "@/components/editor/monaco-workers";
import "@/components/editor/monaco-latex";
import {
  systemFontFamily,
  useMonacoSystemTheme,
  watchMonacoSystemTheme,
} from "@/components/editor/monaco-theme";
import { useTheme } from "@/hooks/use-theme";
import { attachCitations, type CitationScope } from "./editor-citations";
import { publishMonacoSelection } from "@/components/editor/monaco-selection-assistant";

export function SourceEditor({
  path,
  value,
  onChange,
  onSave,
  navigation,
  insertion,
  citations,
  onSourceSelection,
  contextId,
}: {
  path: string;
  contextId?: string;
  value: string;
  onChange: (value: string) => void;
  onSave: () => void;
  navigation?: { line: number; id: number };
  insertion?: { text: string; id: number };
  /** Resolves citation keys; omit to turn citation support off. */
  citations?: CitationScope;
  onSourceSelection?: (
    line: number,
    range: { startLine: number; endLine: number; text: string } | null,
  ) => void;
}) {
  const { t } = useTranslation("bibliography");
  const host = useRef<HTMLDivElement>(null),
    editorRef = useRef<monaco.editor.IStandaloneCodeEditor | null>(null);
  const callbacks = useRef({ onChange, onSave, onSourceSelection });
  callbacks.current = { onChange, onSave, onSourceSelection };
  const citationOptions = useRef({
    scope: citations,
    t: (key: string, options?: Record<string, unknown>) => t(key, options ?? {}),
  });
  citationOptions.current = {
    scope: citations,
    t: (key: string, options?: Record<string, unknown>) => t(key, options ?? {}),
  };
  const { resolved } = useTheme();
  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const model = monaco.editor.createModel(value, "latex");
    const editor = monaco.editor.create(element, {
      model,
      automaticLayout: true,
      occurrencesHighlight: "off",
      selectionHighlight: false,
      minimap: { enabled: false },
      fontFamily: systemFontFamily(),
      fontSize: 13,
      lineHeight: 22,
      wordWrap: "on",
      scrollBeyondLastLine: false,
      padding: { top: 18, bottom: 18 },
      ariaLabel: t("manuscripts.source.editorAria", { path }),
      tabSize: 2,
      quickSuggestions: false,
      wordBasedSuggestions: "off",
      // Frees Ctrl/Cmd+Click for following citations; Alt+Click adds cursors.
      multiCursorModifier: "alt",
    });
    editorRef.current = editor;
    const changed = model.onDidChangeContent(() =>
      callbacks.current.onChange(model.getValue()),
    );
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () =>
      callbacks.current.onSave(),
    );
    // Following every keystroke at once would make the preview jump around.
    let cursorTimer = 0;
    const moved = editor.onDidChangeCursorSelection((event) => {
      window.clearTimeout(cursorTimer);
      const { selection } = event;
      if (contextId) {
        const ranges = [selection, ...event.secondarySelections].filter(item => !item.isEmpty());
        setEditorSelection({
          editorId: contextId, editorKind: "manuscript", editorTitle: path, range: null,
          source: `${contextId}#L${selection.startLineNumber}-L${selection.endLineNumber}`,
          location: { uri: contextId, path, ranges: ranges.map(sourceRange) },
          text: ranges
            .map(item => model.getValueInRange(item)).join("\n"),
        });
        if (editor.hasTextFocus()) {
          publishMonacoSelection(element, () => editorRef.current, model, selection, event.secondarySelections, {
            title: path,
            source: contextId,
            location: { uri: contextId, path, ranges: ranges.map(sourceRange) },
          });
        }
      }
      const range = selection.isEmpty() ? null : {
        text: model.getValueInRange(selection),
        startLine: selection.startLineNumber,
        endLine: selection.endLineNumber - Number(selection.endColumn === 1 && selection.endLineNumber > selection.startLineNumber),
      };
      cursorTimer = window.setTimeout(
        () => callbacks.current.onSourceSelection?.(selection.positionLineNumber, range),
        180,
      );
    });
    const detachCitations = attachCitations(editor, model, {
      tex: path.endsWith(".tex"),
      current: () => ({
        scope: citationOptions.current.scope ?? { articleIds: [], bibContents: [] },
        t: citationOptions.current.t,
      }),
    });
    return () => {
      clearSelectionAssistant(element);
      if (contextId) clearEditorSelection(contextId);
      detachCitations();
      window.clearTimeout(cursorTimer);
      moved.dispose();
      changed.dispose();
      editor.dispose();
      model.dispose();
      editorRef.current = null;
    };
    // Text updates are synchronized below, while changing files creates a fresh editor.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path, contextId]);
  useEffect(() => {
    const model = editorRef.current?.getModel();
    if (model && model.getValue() !== value) {
      model.pushEditOperations(
        [],
        [{ range: model.getFullModelRange(), text: value }],
        () => null,
      );
    }
  }, [value]);
  // Editor chrome and syntax colours follow the app's CSS design tokens.
  useMonacoSystemTheme(resolved === "dark");
  useEffect(() => watchMonacoSystemTheme(), []);
  useEffect(() => {
    if (navigation) {
      editorRef.current?.setPosition({
        lineNumber: navigation.line,
        column: 1,
      });
      editorRef.current?.revealLineInCenter(navigation.line);
      editorRef.current?.focus();
    }
  }, [navigation]);
  useEffect(() => {
    const editor = editorRef.current;
    if (editor && insertion) {
      editor.executeEdits("citation", [
        {
          range: editor.getSelection()!,
          text: insertion.text,
          forceMoveMarkers: true,
        },
      ]);
      editor.focus();
    }
  }, [insertion]);
  return <div className="manuscript-monaco" ref={host} data-editor-model-selection="" />;
}
export function SourceDiff({
  original,
  proposed,
}: {
  original: string;
  proposed: string;
}) {
  const { t } = useTranslation("bibliography");
  const host = useRef<HTMLDivElement>(null);
  const models = useRef<{
    before: monaco.editor.ITextModel;
    after: monaco.editor.ITextModel;
  } | null>(null);
  useEffect(() => {
    const before = monaco.editor.createModel(original, "latex"),
      after = monaco.editor.createModel(proposed, "latex");
    models.current = { before, after };
    const editor = monaco.editor.createDiffEditor(host.current!, {
      automaticLayout: true,
      occurrencesHighlight: "off",
      selectionHighlight: false,
      readOnly: true,
      renderSideBySide: false,
      wordWrap: "on",
      diffWordWrap: "on",
      minimap: { enabled: false },
      fontSize: 12,
      scrollBeyondLastLine: false,
      ariaLabel: t("manuscripts.source.proposedChanges"),
    });
    editor.setModel({ original: before, modified: after });
    const changed = editor.onDidUpdateDiff(() => {
      const first = editor.getLineChanges()?.[0];
      if (first)
        editor
          .getModifiedEditor()
          .revealLineInCenter(Math.max(1, first.modifiedStartLineNumber));
    });
    return () => {
      changed.dispose();
      editor.setModel(null);
      editor.dispose();
      models.current = null;
      before.dispose();
      after.dispose();
    };
    // Models persist while conflict drafts change, avoiding disposed-worker races.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (models.current) {
      if (models.current.before.getValue() !== original)
        models.current.before.setValue(original);
      if (models.current.after.getValue() !== proposed)
        models.current.after.setValue(proposed);
    }
  }, [original, proposed]);
  return (
    <div ref={host} className="manuscript-diff" aria-label={t("manuscripts.source.proposedChanges")} />
  );
}
