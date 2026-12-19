import * as monaco from "monaco-editor";
import {
  clearSelectionAssistant, publishSelectionAssistant, selectionResource,
  type SelectionSourceInfo,
} from "@/features/context";

export function publishMonacoSelection(
  owner: HTMLElement,
  getEditor: () => monaco.editor.IStandaloneCodeEditor | null,
  model: monaco.editor.ITextModel,
  selection: monaco.Selection,
  secondarySelections: readonly monaco.Selection[],
  info: SelectionSourceInfo,
) {
  const ranges = [selection, ...secondarySelections].filter(range => !range.isEmpty());
  const text = ranges.map(range => model.getValueInRange(range)).join("\n\n");
  if (!text.trim()) {
    clearSelectionAssistant(owner);
    return;
  }
  const version = model.getVersionId();
  const range = ranges.length === 1 ? monaco.Range.lift(ranges[0]) : undefined;
  const position = ranges[0].getPosition();
  function isCurrent() {
    const editor = getEditor();
    return Boolean(range && editor?.getModel() === model && !model.isDisposed() &&
      !editor.getOption(monaco.editor.EditorOption.readOnly) &&
      version === model.getVersionId() && model.getValueInRange(range) === text);
  }

  publishSelectionAssistant({
    owner,
    resource: selectionResource(info, text),
    anchor: () => {
      const editor = getEditor();
      if (!editor || editor.getModel() !== model) return null;
      const visible = editor.getScrolledVisiblePosition(position);
      if (!visible) return null;
      const bounds = owner.getBoundingClientRect();
      return new DOMRect(bounds.left + visible.left, bounds.top + visible.top, 1, visible.height);
    },
    focus: () => getEditor()?.focus(),
    edit: range && isCurrent() ? {
      isCurrent,
      currentText: () => !model.isDisposed() && getEditor()?.getModel() === model
        ? model.getValueInRange(model.validateRange(range)) : null,
      subscribe: notify => {
        const change = model.onDidChangeContent(notify);
        const config = getEditor()?.onDidChangeConfiguration(notify);
        const dispose = model.onWillDispose(notify);
        return () => { change.dispose(); config?.dispose(); dispose.dispose(); };
      },
      normalize: replacement => replacement.replace(/\r\n|\r|\n/g, model.isDisposed() ? "\n" : model.getEOL()),
      apply: replacement => {
        const editor = getEditor();
        if (!editor || !isCurrent()) return false;
        editor.pushUndoStop();
        const applied = editor.executeEdits("selection-assistant", [{ range, text: replacement }]);
        editor.pushUndoStop();
        return applied;
      },
    } : undefined,
  });
}

