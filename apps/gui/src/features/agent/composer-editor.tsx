import { forwardRef, useEffect, useImperativeHandle, useRef } from "react";
import { Annotation, Compartment, EditorState, Prec } from "@codemirror/state";
import { EditorView, drawSelection, dropCursor, keymap, placeholder as cmPlaceholder } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import {
  attachWikilinkHoverCards,
  chineseBracketConversionExtension,
  createWikiEntry,
  openWikiEntry,
  refreshWikiLinksEffect,
  useWikiRevision,
  wikiLinkPreviewExtension,
} from "@/features/wiki";
import { cn } from "@/lib/utils";
import { slashCommandPreviewExtension, type SlashCommandItem } from "./slash-commands";

const externalSyncAnnotation = Annotation.define<boolean>();

export type ComposerEditorHandle = {
  focus: () => void;
  replaceRange: (from: number, to: number, insert: string, caret: number) => void;
  insertSlashTrigger: () => void;
};

export type ComposerEditorProps = {
  value: string;
  placeholder: string;
  ariaLabel: string;
  slashCommands?: SlashCommandItem[];
  onChange: (value: string) => void;
  onSelectionChange: (value: string, selectionStart: number, selectionEnd: number) => void;
  onPasteImages?: (files: File[], pastedText: string) => void;
  onSubmitShortcut: () => void;
  onMenuKeyDown?: (event: KeyboardEvent) => boolean;
  className?: string;
};

/**
 * Lightweight CodeMirror 6 input for `AgentComposer`:
 * - Live-renders `[[target]]` and `[[target|display]]` wikilinks as interactive
 *   `.md-wikilink` chips (matching the Wiki editor & reading view), while
 *   revealing editable source when the caret enters a link.
 * - Attaches rich wikilink hover preview cards and Ctrl/Cmd+Click navigation.
 * - Keeps raw markdown (`[[...]]`) in the controlled `value` prop so outgoing
 *   messages, prompt history, and context serialization remain plain markdown.
 */
export const ComposerEditor = forwardRef<ComposerEditorHandle, ComposerEditorProps>(
  function ComposerEditor(props, ref) {
    const mountRef = useRef<HTMLDivElement | null>(null);
    const viewRef = useRef<EditorView | null>(null);
    const placeholderCompartmentRef = useRef(new Compartment());
    const attrsCompartmentRef = useRef(new Compartment());
    const slashCompartmentRef = useRef(new Compartment());
    const emittedQueueRef = useRef<string[]>([]);
    const initialValueRef = useRef(props.value);
    const wikiRevision = useWikiRevision();

    const callbacksRef = useRef({
      onChange: props.onChange,
      onSelectionChange: props.onSelectionChange,
      onPasteImages: props.onPasteImages,
      onSubmitShortcut: props.onSubmitShortcut,
      onMenuKeyDown: props.onMenuKeyDown,
    });
    callbacksRef.current = {
      onChange: props.onChange,
      onSelectionChange: props.onSelectionChange,
      onPasteImages: props.onPasteImages,
      onSubmitShortcut: props.onSubmitShortcut,
      onMenuKeyDown: props.onMenuKeyDown,
    };

    useImperativeHandle(ref, () => ({
      focus() {
        viewRef.current?.focus();
      },
      replaceRange(from, to, insert, caret) {
        const view = viewRef.current;
        if (!view) return;
        const clampedFrom = Math.max(0, Math.min(from, view.state.doc.length));
        const clampedTo = Math.max(clampedFrom, Math.min(to, view.state.doc.length));
        const nextLen = view.state.doc.length - (clampedTo - clampedFrom) + insert.length;
        const clampedCaret = Math.max(0, Math.min(caret, nextLen));
        view.dispatch({
          changes: { from: clampedFrom, to: clampedTo, insert },
          selection: { anchor: clampedCaret },
          scrollIntoView: true,
        });
        view.focus();
      },
      insertSlashTrigger() {
        const view = viewRef.current;
        if (!view) return;
        const doc = view.state.doc.toString();
        const sel = view.state.selection.main;
        const before = doc.slice(0, sel.from);
        const needsSpace = before.length > 0 && !/\s$/.test(before);
        const insert = needsSpace ? " /" : "/";
        const caret = sel.from + insert.length;
        view.dispatch({
          changes: { from: sel.from, to: sel.to, insert },
          selection: { anchor: caret },
          scrollIntoView: true,
        });
        view.focus();
      },
    }));

    const buildContentAttributes = (ariaLabel: string, placeholder: string) =>
      EditorView.contentAttributes.of({
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": ariaLabel,
        "aria-placeholder": placeholder,
        placeholder,
        enterkeyhint: "enter",
        autocapitalize: "sentences",
        "data-composer-input": "",
      });

    useEffect(() => {
      const mount = mountRef.current;
      if (!mount) return;
      let disposed = false;

      const placeholderCompartment = placeholderCompartmentRef.current;
      const attrsCompartment = attrsCompartmentRef.current;
      const slashCompartment = slashCompartmentRef.current;

      const state = EditorState.create({
        doc: initialValueRef.current,
        extensions: [
          history(),
          drawSelection(),
          dropCursor(),
          EditorView.lineWrapping,
          placeholderCompartment.of(cmPlaceholder(props.placeholder)),
          attrsCompartment.of(buildContentAttributes(props.ariaLabel, props.placeholder)),
          slashCompartment.of(slashCommandPreviewExtension(props.slashCommands ?? [])),
          wikiLinkPreviewExtension({ revealBoundary: "inside" }),
          chineseBracketConversionExtension(),
          Prec.highest(
            EditorView.domEventHandlers({
              keydown(event) {
                if (event.isComposing || event.keyCode === 229) return false;
                if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
                  event.preventDefault();
                  event.stopPropagation();
                  callbacksRef.current.onSubmitShortcut();
                  return true;
                }
                if (callbacksRef.current.onMenuKeyDown?.(event)) {
                  return true;
                }
                return false;
              },
              compositionend(_event, view) {
                queueMicrotask(() => {
                  if (disposed || view.composing) return;
                  const sel = view.state.selection.main;
                  callbacksRef.current.onSelectionChange(view.state.doc.toString(), sel.from, sel.to);
                });
                return false;
              },
            }),
          ),
          keymap.of([...defaultKeymap, ...historyKeymap]),
          EditorView.updateListener.of((update) => {
            if (disposed) return;
            const docText = update.state.doc.toString();
            if (update.docChanged) {
              update.view.contentDOM.dataset.composerValue = docText;
              const isExternal = update.transactions.some((tr) =>
                tr.annotation(externalSyncAnnotation),
              );
              if (!isExternal) {
                emittedQueueRef.current.push(docText);
                callbacksRef.current.onChange(docText);
              }
            }
            if ((update.docChanged || update.selectionSet) && !update.view.composing) {
              const sel = update.state.selection.main;
              callbacksRef.current.onSelectionChange(docText, sel.from, sel.to);
            }
          }),
        ],
      });

      const view = new EditorView({ state, parent: mount });
      view.contentDOM.dataset.composerValue = initialValueRef.current;
      viewRef.current = view;

      // Capture-phase image paste listener (runs before CodeMirror's text paste).
      const onPaste = (event: ClipboardEvent) => {
        if (!event.clipboardData || event.defaultPrevented) return;
        const data = event.clipboardData;
        const fromItems = Array.from(data.items ?? [])
          .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
          .map((item) => item.getAsFile())
          .filter((file): file is File => Boolean(file));
        const files = fromItems.length
          ? fromItems
          : Array.from(data.files ?? []).filter((file) => file.type.startsWith("image/"));
        if (!files.length || !callbacksRef.current.onPasteImages) return;
        event.preventDefault();
        event.stopPropagation();
        callbacksRef.current.onPasteImages(files, data.getData("text/plain"));
      };
      mount.addEventListener("paste", onPaste, true);

      const releaseWikilinkHover = attachWikilinkHoverCards(mount, {
        hintMode: "editor",
        onOpenEntry: (id, newTab) => {
          openWikiEntry(id, { forceNew: newTab });
        },
        onMissingLink: (title) => {
          void createWikiEntry(title);
        },
      });

      return () => {
        disposed = true;
        viewRef.current = null;
        mount.removeEventListener("paste", onPaste, true);
        releaseWikilinkHover();
        view.destroy();
      };
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    // Keep placeholder and ARIA attributes in sync with i18n locale changes.
    useEffect(() => {
      const view = viewRef.current;
      if (!view) return;
      view.dispatch({
        effects: [
          placeholderCompartmentRef.current.reconfigure(cmPlaceholder(props.placeholder)),
          attrsCompartmentRef.current.reconfigure(
            buildContentAttributes(props.ariaLabel, props.placeholder),
          ),
        ],
      });
    }, [props.ariaLabel, props.placeholder]);

    // Sync external draft changes (send clear, agent switch, Ctrl+R history, failed-send restore).
    useEffect(() => {
      const view = viewRef.current;
      if (!view) return;
      const currentDoc = view.state.doc.toString();
      if (props.value === currentDoc) {
        view.contentDOM.dataset.composerValue = props.value;
        emittedQueueRef.current = [];
        return;
      }
      const echoIndex = emittedQueueRef.current.indexOf(props.value);
      if (echoIndex !== -1) {
        emittedQueueRef.current.splice(0, echoIndex + 1);
        return;
      }
      emittedQueueRef.current = [];
      const nextAnchor = Math.min(view.state.selection.main.head, props.value.length);
      view.dispatch({
        changes: { from: 0, to: currentDoc.length, insert: props.value },
        selection: { anchor: nextAnchor },
        annotations: externalSyncAnnotation.of(true),
      });
      view.contentDOM.dataset.composerValue = props.value;
    }, [props.value]);

    // Keep slash command decorations synchronized with available commands.
    useEffect(() => {
      const view = viewRef.current;
      if (!view) return;
      view.dispatch({
        effects: slashCompartmentRef.current.reconfigure(
          slashCommandPreviewExtension(props.slashCommands ?? []),
        ),
      });
    }, [props.slashCommands]);

    // Refresh wikilink resolved/missing chip styling when wiki entries change.
    useEffect(() => {
      const view = viewRef.current;
      if (!view || wikiRevision === 0) return;
      view.dispatch({ effects: refreshWikiLinksEffect.of(wikiRevision) });
    }, [wikiRevision]);

    return (
      <div
        ref={mountRef}
        data-slot="composer-editor"
        className={cn("agent-composer-editor min-w-0 flex-1", props.className)}
      />
    );
  },
);
