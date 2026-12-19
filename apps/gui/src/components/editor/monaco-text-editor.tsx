import { clearSelectionAssistant, sourceRange, type SelectionSourceInfo, type SourceRange } from "@/features/context";
import { useEffect, useMemo, useRef } from "react";
import * as monaco from "monaco-editor";
import { useTheme } from "@/hooks/use-theme";
import "./monaco-workers";
import { MONACO_SYSTEM_THEME, useMonacoSystemTheme, watchMonacoSystemTheme } from "./monaco-theme";
import { getMonacoPreferences, MONACO_DEFAULT_OPTIONS, subscribeMonacoPreferences } from "./monaco-preferences";
import { publishMonacoSelection } from "./monaco-selection-assistant";

let nextModelId = 0;

export function monacoLanguageForPath(path: string): string {
  const name = (path.split("/").pop() ?? path).toLowerCase();
  const languages = monaco.languages.getLanguages();
  const byName = languages.find((language) =>
    language.filenames?.some((filename) => filename.toLowerCase() === name),
  );
  if (byName) return byName.id;
  if (name === ".zshrc" || name.endsWith(".zsh")) return "shell";

  // Prefer compound extensions such as .d.ts over shorter ones.
  const extensions = languages.flatMap(({ id, extensions }) =>
    (extensions ?? []).map((extension) => ({ id, extension: extension.toLowerCase() })),
  ).sort((a, b) => b.extension.length - a.extension.length);
  return extensions.find(({ extension }) => name.endsWith(extension))?.id ?? "plaintext";
}

export function MonacoTextEditor({ path, initialText, position, ariaLabel, readOnly, onChange, onSave, onSelectionChange, selectionSource }: {
  path: string;
  initialText: string;
  position?: monaco.IPosition;
  ariaLabel: string;
  readOnly: boolean;
  onChange: (text: string) => void;
  onSave: () => void;
  onSelectionChange: (text: string, lines?: string, ranges?: readonly SourceRange[]) => void;
  selectionSource?: () => SelectionSourceInfo;
}) {
  const host = useRef<HTMLDivElement>(null);
  const callbacks = useRef({ onChange, onSave, onSelectionChange, ariaLabel, readOnly, selectionSource });
  callbacks.current = { onChange, onSave, onSelectionChange, ariaLabel, readOnly, selectionSource };
  const { resolved } = useTheme();
  const language = useMemo(() => monacoLanguageForPath(path), [path]);
  const editorRef = useRef<monaco.editor.IStandaloneCodeEditor | null>(null);

  useMonacoSystemTheme(resolved === "dark");
  useEffect(() => watchMonacoSystemTheme(), []);
  useEffect(() => {
    const element = host.current;
    if (!element) return;
    const uri = monaco.Uri.from({ scheme: "inmemory", path: `/workspace-file/${++nextModelId}/${path}` });
    let model: monaco.editor.ITextModel | undefined;
    let change: monaco.IDisposable | undefined;

    const configure = () => {
      const previous = editorRef.current;
      const state = previous?.saveViewState();
      const focus = !previous || previous.hasTextFocus();
      previous?.dispose();

      const options = structuredClone(getMonacoPreferences());
      const mode = options.language ?? language;
      const editor = monaco.editor.create(element, {
        ...MONACO_DEFAULT_OPTIONS,
        ...options,
        minimap: { ...MONACO_DEFAULT_OPTIONS.minimap, ...options.minimap },
        padding: { ...MONACO_DEFAULT_OPTIONS.padding, ...options.padding },
        theme: options.theme ?? MONACO_SYSTEM_THEME,
        model: null,
        ariaLabel: callbacks.current.ariaLabel,
        readOnly: callbacks.current.readOnly,
        domReadOnly: callbacks.current.readOnly,
      });
      editorRef.current = editor;
      if (model) {
        if (model.getLanguageId() !== mode) monaco.editor.setModelLanguage(model, mode);
      } else {
        model = monaco.editor.createModel(initialText, mode, uri);
        change = model.onDidChangeContent(() => {
          if (model) callbacks.current.onChange(model.getValue(monaco.editor.EndOfLinePreference.LF));
        });
      }
      editor.setModel(model);
      if (state) editor.restoreViewState(state);
      const selectionModel = model;
      editor.onDidChangeCursorSelection(({ selection, secondarySelections }) => {
        const ranges = [selection, ...secondarySelections].filter(range => !range.isEmpty());
        const text = ranges.map(range => selectionModel.getValueInRange(range, monaco.editor.EndOfLinePreference.LF)).join("\n");
        const lines = ranges.map(range => `L${range.startLineNumber}-L${range.endLineNumber}`).join(", ");
        callbacks.current.onSelectionChange(text, lines || undefined, ranges);
        if (callbacks.current.selectionSource && editor.hasTextFocus()) {
          const source = callbacks.current.selectionSource();
          publishMonacoSelection(element, () => editorRef.current, selectionModel, selection, secondarySelections, {
            ...source, location: { ...source.location, ranges: ranges.map(sourceRange) },
          });
        }
      });
      editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => callbacks.current.onSave());
      if (focus) editor.focus();
    };
    configure();
    const stop = subscribeMonacoPreferences(configure);
    return () => {
      stop();
      change?.dispose();
      editorRef.current?.dispose();
      editorRef.current = null;
      model?.dispose();
      callbacks.current.onSelectionChange("");
      clearSelectionAssistant(element);
    };
  }, [initialText, language, path]);
  useEffect(() => editorRef.current?.updateOptions({ ariaLabel, readOnly, domReadOnly: readOnly }), [ariaLabel, initialText, language, path, readOnly]);

  useEffect(() => {
    const editor = editorRef.current;
    const model = editor?.getModel();
    if (!position || !editor || !model) return;
    const target = model.validatePosition(position);
    editor.setPosition(target);
    editor.revealPositionInCenter(target);
  }, [initialText, language, path, position]);

  return <div ref={host} className="min-h-0 flex-1" data-editor-model-selection="" data-testid="monaco-text-editor" />;
}
