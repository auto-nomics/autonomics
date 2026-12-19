import { useCallback, useEffect, useRef, useState } from "react";
import { Annotation, Compartment, EditorState } from "@codemirror/state";
import { EditorView, drawSelection, dropCursor, keymap, placeholder as cmPlaceholder } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, isolateHistory } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { languages } from "@codemirror/language-data";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { wikiImageMarkdown } from "@/lib/wiki-attachment-ref";
import { getResolvedTheme, subscribeTheme } from "@/lib/theme";
import {
  clearEditorSelection, clearSelectionAssistant, publishSelectionAssistant, selectionResource, setEditorSelection,
} from "@/features/context";
import { attachCitationHoverCards } from "../citation-hover-card";
import { attachWikilinkHoverCards } from "../wikilink-hover-card";
import { openWikiEntry } from "../wiki-state";
import {
  getWikiPreferences,
  updateWikiPreferences,
  useWikiPreferences,
} from "../wiki-preferences";
import { uploadAttachment } from "../wiki-api";
import {
  applyWikiLinkCompletion,
  findActiveWikiLinkQuery,
  warmWikiEntryCache,
} from "../wikilink-suggest";
import { applyCitationCompletion, findActiveCitationQuery } from "../citation-suggest";
import { CitationPopup } from "./citation-popup";
import { extractHeadings } from "./editor-commands";
import { popupAnchorFor, type EditorPopupAnchor } from "./editor-popup-anchor";
import { chineseBracketConversionExtension, wikiKeymapExtension } from "./editor-extensions";
import { wikiEditorBaseTheme, wikiSourceModeTheme, wikiSyntaxTheme } from "./editor-theme";
import { EditorToolbar } from "./editor-toolbar";
import { livePreviewExtension } from "./live-preview";
import type { EditingMode, ImageUploadJob, OutlineItem, WikiMarkdownEditorProps } from "./types";
import { WikiLinkPopup, type WikiLinkPopupState } from "./wikilink-popup";

const externalSyncAnnotation = Annotation.define<boolean>();

const uploadMarker = (token: string) => `<!--wiki-image-upload:${token}-->`;

type EditorPopupState =
  | ({ kind: "wikilink" } & WikiLinkPopupState)
  | { kind: "citation"; query: string; anchor: EditorPopupAnchor };

export function WikiMarkdownEditor({
  entryId,
  cellId,
  entryTitle,
  initialContent,
  onChange,
  onUploadsChange,
  onUploaded,
  getContent,
  onSaveNext,
  onExitMaximize,
  onOpenEntry,
  onMissingLink,
  header,
}: WikiMarkdownEditorProps) {
  const { t } = useTranslation("wiki");
  const rootRef = useRef<HTMLDivElement>(null);
  const editorMountRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const titleRef = useRef(entryTitle);
  titleRef.current = entryTitle;
  const modeCompartmentRef = useRef(new Compartment());
  const themeCompartmentRef = useRef(new Compartment());
  const spellcheckCompartmentRef = useRef(new Compartment());
  const bracketsCompartmentRef = useRef(new Compartment());
  const wikiPrefs = useWikiPreferences();

  const callbacksRef = useRef({ onChange, onUploadsChange, onUploaded, getContent, onSaveNext, onExitMaximize, onOpenEntry, onMissingLink });
  callbacksRef.current = { onChange, onUploadsChange, onUploaded, getContent, onSaveNext, onExitMaximize, onOpenEntry, onMissingLink };

  const [ready, setReady] = useState(false);
  const [editingMode, setEditingMode] = useState<EditingMode>(() => getWikiPreferences().editing_mode);
  const editingModeRef = useRef<EditingMode>(editingMode);
  editingModeRef.current = editingMode;

  const [isDark, setIsDark] = useState(() => getResolvedTheme() === "dark");
  const isDarkRef = useRef(isDark);
  isDarkRef.current = isDark;

  const [outlineOpen, setOutlineOpen] = useState(() => getWikiPreferences().show_outline_by_default);
  const outlineOpenRef = useRef(outlineOpen);
  outlineOpenRef.current = outlineOpen;
  const [outline, setOutline] = useState<OutlineItem[]>([]);

  const [uploads, setUploads] = useState<ImageUploadJob[]>([]);
  const [editorPopup, setEditorPopup] = useState<EditorPopupState | null>(null);
  const editorPopupOpenRef = useRef(false);
  const wikilinkPopupQueryRef = useRef<WikiLinkPopupState | null>(null);
  const citationPopupQueryRef = useRef<string | null>(null);
  wikilinkPopupQueryRef.current = editorPopup?.kind === "wikilink" ? editorPopup : null;
  citationPopupQueryRef.current = editorPopup?.kind === "citation" ? editorPopup.query : null;

  const lastPublishedRef = useRef<string>(getContent());
  const uploadActionsRef = useRef({
    uploadImages: (_files: File[]) => {},
    retry: (_token: string) => {},
    remove: (_token: string) => {},
  });

  const applyEditingMode = useCallback(
    (next: EditingMode, persist: boolean) => {
      if (next === editingModeRef.current) return;
      editingModeRef.current = next;
      setEditingMode(next);
      if (persist) {
        void updateWikiPreferences({ editing_mode: next }).catch(() => {
          // Local cache already updated when offline.
        });
      }
      const view = viewRef.current;
      if (view) {
        view.dispatch({
          effects: modeCompartmentRef.current.reconfigure(
            next === "ir"
              ? livePreviewExtension({ entryId, dark: isDarkRef.current, initialFocused: view.hasFocus })
              : wikiSourceModeTheme,
          ),
        });
      }
    },
    [entryId],
  );

  const switchMode = useCallback(
    (next: EditingMode) => {
      applyEditingMode(next, true);
    },
    [applyEditingMode],
  );

  useEffect(() => {
    if (wikiPrefs.editing_mode !== editingModeRef.current) {
      applyEditingMode(wikiPrefs.editing_mode, false);
    }
  }, [wikiPrefs.editing_mode, applyEditingMode]);

  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: [
        spellcheckCompartmentRef.current.reconfigure(
          EditorView.contentAttributes.of({
            "aria-label": t("vditor.bodyAria"),
            spellcheck: wikiPrefs.spellcheck ? "true" : "false",
          }),
        ),
        bracketsCompartmentRef.current.reconfigure(
          wikiPrefs.chinese_bracket_conversion ? chineseBracketConversionExtension() : [],
        ),
      ],
    });
  }, [wikiPrefs.spellcheck, wikiPrefs.chinese_bracket_conversion, t]);

  const switchModeRef = useRef(switchMode);
  switchModeRef.current = switchMode;

  // One popup at a time: a `[[wikilink` wins over a `[@citation`.
  const updateEditorPopup = useCallback((view: EditorView) => {
    const sel = view.state.selection.main;
    const text = view.state.doc.toString();
    const rootEl = rootRef.current;
    const wikilink = findActiveWikiLinkQuery(text, sel.from, sel.to);
    const citation = wikilink ? null : findActiveCitationQuery(text, sel.from, sel.to);
    const anchor = rootEl ? popupAnchorFor(rootEl, view, (wikilink ?? citation)?.start ?? null) : null;
    if (!anchor) {
      setEditorPopup(null);
      return;
    }
    setEditorPopup(
      wikilink
        ? { kind: "wikilink", query: wikilink, ...anchor }
        : { kind: "citation", query: citation?.query ?? "", anchor },
    );
  }, []);

  const handleSelectWikiLink = useCallback((title: string) => {
    const view = viewRef.current;
    const current = wikilinkPopupQueryRef.current;
    if (!view || !current) return;
    const value = view.state.doc.toString();
    const applied = applyWikiLinkCompletion(value, current.query, title);
    const consumeEnd =
      value.slice(current.query.end, current.query.end + 2) === "]]"
        ? current.query.end + 2
        : current.query.end;
    const inserted = `[[${title}]]`;
    view.dispatch({
      changes: { from: current.query.start, to: consumeEnd, insert: inserted },
      selection: { anchor: applied.caret },
      scrollIntoView: true,
    });
    setEditorPopup(null);
    view.focus();
  }, []);

  const handleSelectCitation = useCallback((citekey: string) => {
    const view = viewRef.current;
    const query = citationPopupQueryRef.current;
    if (!view || query === null) return;
    const value = view.state.doc.toString();
    const active = findActiveCitationQuery(value, view.state.selection.main.from, view.state.selection.main.to);
    if (!active || active.query !== query) return;
    const change = applyCitationCompletion(value, active, citekey);
    view.dispatch({
      changes: change,
      selection: { anchor: change.from + change.insert.length },
      scrollIntoView: true,
    });
    setEditorPopup(null);
    view.focus();
  }, []);

  // Main editor & upload lifecycle
  useEffect(() => {
    const mount = editorMountRef.current;
    const rootEl = rootRef.current;
    if (!mount || !rootEl) return;

    let disposed = false;
    const jobs = new Map<string, ImageUploadJob>();
    const detached: string[] = [];
    const initialDoc = callbacksRef.current.getContent();
    lastPublishedRef.current = initialDoc;
    const darkNow = getResolvedTheme() === "dark";
    isDarkRef.current = darkNow;
    setIsDark(darkNow);

    void warmWikiEntryCache();

    const notifyUploads = () => {
      if (disposed) return;
      setUploads([...jobs.values()]);
      callbacksRef.current.onUploadsChange?.(jobs.size > 0);
    };

    const replaceMarkerInView = (token: string, replacement: string) => {
      const view = viewRef.current;
      if (!view) return;
      const needle = uploadMarker(token);
      const docText = view.state.doc.toString();
      const idx = docText.indexOf(needle);
      if (idx < 0) return;
      view.dispatch({
        changes: { from: idx, to: idx + needle.length, insert: replacement },
      });
    };

    const deliverDetached = () => {
      while (detached.length) {
        const token = detached[0];
        const job = jobs.get(token);
        if (!job) {
          detached.shift();
          continue;
        }
        if (!job.done) break;
        detached.shift();
        jobs.delete(token);
        callbacksRef.current.onUploaded?.(job.done);
      }
    };

    const runUpload = async (job: ImageUploadJob) => {
      job.error = undefined;
      notifyUploads();
      try {
        const meta = await uploadAttachment(entryId, job.file);
        if (disposed || !jobs.has(job.token)) return;
        if (callbacksRef.current.onUploaded) {
          job.done = meta;
          deliverDetached();
        } else {
          jobs.delete(job.token);
          replaceMarkerInView(
            job.token,
            wikiImageMarkdown(entryId, meta.attachment_id ?? meta.id ?? "", meta.filename),
          );
        }
      } catch (error) {
        if (disposed || !jobs.has(job.token)) return;
        job.error = error instanceof Error ? error.message : String(error);
        toast.error(t("vditor.uploadToast", { error: job.error }));
      }
      if (!disposed) notifyUploads();
    };

    const uploadImages = (files: File[]) => {
      if (disposed) return;
      const images = files.filter((file) => file?.type.startsWith("image/"));
      if (!images.length) return;
      const added: ImageUploadJob[] = images.map((file) => ({
        token: crypto.randomUUID(),
        file,
      }));
      for (const job of added) jobs.set(job.token, job);
      notifyUploads();

      const view = viewRef.current;
      view?.focus();

      if (callbacksRef.current.onUploaded) {
        for (const job of added) {
          detached.push(job.token);
          void runUpload(job);
        }
        return;
      }

      if (view) {
        const sel = view.state.selection.main;
        const snippet = `\n\n${added.map((j) => uploadMarker(j.token)).join("\n\n")}\n\n`;
        view.dispatch({
          changes: { from: sel.from, to: sel.to, insert: snippet },
          selection: { anchor: sel.from + snippet.length },
          scrollIntoView: true,
        });
      }
      for (const job of added) void runUpload(job);
    };

    uploadActionsRef.current = {
      uploadImages,
      retry(token) {
        const job = jobs.get(token);
        if (job?.error) void runUpload(job);
      },
      remove(token) {
        jobs.delete(token);
        replaceMarkerInView(token, "");
        deliverDetached();
        notifyUploads();
      },
    };

    const modeCompartment = modeCompartmentRef.current;
    const themeCompartment = themeCompartmentRef.current;
    const spellcheckCompartment = spellcheckCompartmentRef.current;
    const bracketsCompartment = bracketsCompartmentRef.current;
    const initialPrefs = getWikiPreferences();
    const startMode = editingModeRef.current;

    const changes = new EventTarget();
    const selectionId = `wiki:${entryId}/${cellId}`;
    let selectionVersion = 0;
    const state = EditorState.create({
      doc: initialDoc,
      extensions: [
        history(),
        drawSelection(),
        dropCursor(),
        EditorView.lineWrapping,
        cmPlaceholder(t("vditor.placeholder")),
        spellcheckCompartment.of(
          EditorView.contentAttributes.of({
            "aria-label": t("vditor.bodyAria"),
            spellcheck: initialPrefs.spellcheck ? "true" : "false",
          }),
        ),
        markdown({ base: markdownLanguage, codeLanguages: languages }),
        wikiEditorBaseTheme,
        themeCompartment.of(wikiSyntaxTheme(darkNow)),
        modeCompartment.of(
          startMode === "ir"
            ? livePreviewExtension({ entryId, dark: darkNow })
            : wikiSourceModeTheme,
        ),
        bracketsCompartment.of(
          initialPrefs.chinese_bracket_conversion ? chineseBracketConversionExtension() : [],
        ),
        wikiKeymapExtension({
          getOnSaveNext: () => callbacksRef.current.onSaveNext,
          getOnExitMaximize: () => callbacksRef.current.onExitMaximize,
          switchMode: (mode) => switchModeRef.current(mode),
          isPopupOpen: () => editorPopupOpenRef.current,
        }),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        EditorView.updateListener.of((update) => {
          if (disposed) return;
          if (update.docChanged) {
            selectionVersion++;
            changes.dispatchEvent(new Event("change"));
            const isExternal = update.transactions.some((tr) =>
              tr.annotation(externalSyncAnnotation),
            );
            const value = update.state.doc.toString();
            if (!isExternal && value !== lastPublishedRef.current) {
              lastPublishedRef.current = value;
              callbacksRef.current.onChange(value);
            }
            if (outlineOpenRef.current) {
              setOutline(extractHeadings(update.state.doc));
            }
          }
          if (update.docChanged || update.selectionSet) {
            updateEditorPopup(update.view);
          }
          if ((update.docChanged || update.selectionSet) && update.view.hasFocus) {
            const current = update.state;
            const ranges = current.selection.ranges.filter(range => !range.empty);
            const text = ranges.map(range => current.sliceDoc(range.from, range.to)).join("\n\n");
            if (!text.trim()) {
              clearEditorSelection(selectionId);
              clearSelectionAssistant(mount);
              return;
            }
            const point = current.selection.main.head;
            const range = ranges.length === 1 ? ranges[0] : undefined;
            const version = selectionVersion;
            const isCurrent = () => Boolean(range && !disposed && viewRef.current === update.view &&
              mount.isConnected && !update.view.state.readOnly && selectionVersion === version &&
              update.view.state.sliceDoc(range.from, range.to) === text);
            const uri = `wiki:${entryId}`;
            const resource = selectionResource({
              title: titleRef.current, source: uri,
              location: { uri, entryId, cellId, sourceRanges: ranges.map(({ from, to }) => ({ from, to })) },
            }, text);
            setEditorSelection({
              editorId: selectionId, editorKind: "wiki-entry", editorTitle: resource.title,
              source: uri, location: resource.location, text, range: null,
            });
            publishSelectionAssistant({
              owner: mount,
              resource,
              anchor: () => {
                if (disposed || point > update.view.state.doc.length) return null;
                const rect = update.view.coordsAtPos(point);
                return rect ? DOMRect.fromRect({ x: rect.left, y: rect.top, width: 1, height: rect.bottom - rect.top }) : null;
              },
              focus: () => { if (!disposed) update.view.focus(); },
              edit: range && !current.readOnly ? {
                isCurrent,
                currentText: () => {
                  if (disposed || viewRef.current !== update.view) return null;
                  const state = update.view.state;
                  return state.sliceDoc(Math.min(state.doc.length, range.from), Math.min(state.doc.length, range.to));
                },
                subscribe: notify => {
                  changes.addEventListener("change", notify);
                  return () => changes.removeEventListener("change", notify);
                },
                normalize: replacement => replacement.replace(/\r\n|\r/g, "\n"),
                apply: replacement => {
                  if (!isCurrent()) return false;
                  update.view.dispatch({
                    changes: { from: range.from, to: range.to, insert: replacement },
                    annotations: isolateHistory.of("full"),
                  });
                  return true;
                },
              } : undefined,
            });
          }
        }),
      ],
    });

    const view = new EditorView({ state, parent: mount });
    viewRef.current = view;
    setOutline(extractHeadings(view.state.doc));
    setReady(true);

    // Capture-phase image paste listener (before CodeMirror's text paste)
    const onPaste = (event: ClipboardEvent) => {
      if (!event.clipboardData || event.defaultPrevented) return;
      const data = event.clipboardData;
      const items = Array.from(data.items ?? [])
        .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
        .map((item) => item.getAsFile())
        .filter((file): file is File => file !== null);
      const images = items.length
        ? items
        : Array.from(data.files ?? []).filter((file) => file.type.startsWith("image/"));
      if (!images.length) return;
      event.preventDefault();
      event.stopPropagation();
      uploadImages(images);
    };
    rootEl.addEventListener("paste", onPaste, true);

    const releaseCitations = attachCitationHoverCards(mount);
    const releaseWikilinkHover = attachWikilinkHoverCards(mount, {
      hintMode: "editor",
      onOpenEntry: (id, newTab) => {
        if (callbacksRef.current.onOpenEntry) {
          callbacksRef.current.onOpenEntry(id, newTab);
        } else {
          openWikiEntry(id, { forceNew: newTab });
        }
      },
      onMissingLink: (title) => {
        if (callbacksRef.current.onMissingLink) {
          callbacksRef.current.onMissingLink(title);
        } else {
          toast.info(t("vditor.wikilinkToast", { title }));
        }
      },
    });

    const unsubscribeTheme = subscribeTheme(() => {
      if (disposed) return;
      const nextDark = getResolvedTheme() === "dark";
      isDarkRef.current = nextDark;
      setIsDark(nextDark);
      const effects = [themeCompartment.reconfigure(wikiSyntaxTheme(nextDark))];
      if (editingModeRef.current === "ir") {
        effects.push(
          modeCompartment.reconfigure(
            livePreviewExtension({ entryId, dark: nextDark, initialFocused: view.hasFocus }),
          ),
        );
      }
      view.dispatch({ effects });
    });

    return () => {
      disposed = true;
      viewRef.current = null;
      unsubscribeTheme();
      releaseCitations();
      releaseWikilinkHover();
      rootEl.removeEventListener("paste", onPaste, true);
      const current = callbacksRef.current.getContent();
      const cleaned = current.replace(
        /<!--wiki-image-upload:([^>]+)-->/g,
        (match, token: string) => (jobs.has(token) ? "" : match),
      );
      if (cleaned !== current) callbacksRef.current.onChange(cleaned);
      callbacksRef.current.onUploadsChange?.(false);
      clearEditorSelection(selectionId);
      clearSelectionAssistant(mount);
      view.destroy();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [entryId, cellId]);

  // Sync external content changes without disturbing active edits
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const latest = callbacksRef.current.getContent();
    if (latest === lastPublishedRef.current) return;
    const currentDoc = view.state.doc.toString();
    if (latest === currentDoc) {
      lastPublishedRef.current = latest;
      return;
    }
    lastPublishedRef.current = latest;
    view.dispatch({
      changes: { from: 0, to: currentDoc.length, insert: latest },
      annotations: externalSyncAnnotation.of(true),
    });
    if (outlineOpenRef.current) {
      setOutline(extractHeadings(view.state.doc));
    }
  }, [initialContent]);

  // Refresh outline when opened
  useEffect(() => {
    if (outlineOpen && viewRef.current) {
      setOutline(extractHeadings(viewRef.current.state.doc));
    }
  }, [outlineOpen]);

  const jumpToHeading = (pos: number) => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      selection: { anchor: Math.min(pos, view.state.doc.length) },
      scrollIntoView: true,
    });
    view.focus();
  };

  return (
    <div
      ref={rootRef}
      className={`wiki-md-editor flex min-h-0 flex-1 flex-col${isDark ? " is-dark" : ""}`}
      data-wiki-editor-mode={editingMode}
      data-wiki-theme={isDark ? "dark" : "light"}
    >
      <EditorToolbar
        viewRef={viewRef}
        editingMode={editingMode}
        outlineOpen={outlineOpen}
        ready={ready}
        onSwitchMode={switchMode}
        onToggleOutline={() => setOutlineOpen((v) => !v)}
        onUploadFiles={(files) => uploadActionsRef.current.uploadImages(files)}
      />

      {uploads.length > 0 && (
        <div className="shrink-0 space-y-1 border-b px-6 py-2 text-xs" aria-live="polite">
          {uploads.map((job) => (
            <div key={job.token} className="flex flex-wrap items-center gap-2">
              <span>
                {job.file.name || t("vditor.pastedImage")}：
                {job.error
                  ? t("vditor.uploadFailed", { error: job.error })
                  : t("vditor.uploading")}
              </span>
              {job.error && (
                <button
                  type="button"
                  className="underline"
                  onClick={() => uploadActionsRef.current.retry(job.token)}
                >
                  {t("vditor.retry")}
                </button>
              )}
              <button
                type="button"
                className="underline"
                onClick={() => uploadActionsRef.current.remove(job.token)}
              >
                {t("vditor.removePlaceholder")}
              </button>
            </div>
          ))}
        </div>
      )}

      <div className="wiki-md-editor-workspace flex min-h-0 flex-1">
        {outlineOpen && (
          <aside className="wiki-editor-outline" aria-label="文档大纲">
            <div className="wiki-editor-outline-title">大纲</div>
            {outline.length === 0 ? (
              <p className="px-2 py-1 text-xs text-muted-foreground">暂无标题</p>
            ) : (
              <ul className="m-0 list-none space-y-0.5 p-0">
                {outline.map((item) => (
                  <li key={`${item.line}:${item.pos}`}>
                    <button
                      type="button"
                      className="wiki-editor-outline-item"
                      style={{ paddingLeft: `${(item.level - 1) * 10 + 8}px` }}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => jumpToHeading(item.pos)}
                    >
                      <span className="font-mono text-[10px] text-muted-foreground">
                        H{item.level}
                      </span>
                      <span className="truncate">{item.text}</span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </aside>
        )}

        <div className="wiki-md-editor-document min-h-0 flex-1">
          {header && (
            <div
              className="wiki-editor-metadata px-6 pt-4"
              aria-label={t("vditor.metadataAria")}
            >
              {header}
            </div>
          )}
          <div
            ref={editorMountRef}
            data-editor-model-selection=""
            className={`wiki-md-editor-surface${editingMode === "ir" ? " is-ir" : " is-sv"}`}
            aria-busy={!ready}
          />
        </div>
      </div>

      {editorPopup?.kind === "citation" ? (
        <CitationPopup
          anchor={editorPopup.anchor}
          query={editorPopup.query}
          onSelect={handleSelectCitation}
          onClose={() => setEditorPopup(null)}
          onActiveChange={(open) => {
            editorPopupOpenRef.current = open;
          }}
        />
      ) : (
        <WikiLinkPopup
          state={wikilinkPopupQueryRef.current}
          onSelect={handleSelectWikiLink}
          onClose={() => setEditorPopup(null)}
          onActiveChange={(open) => {
            editorPopupOpenRef.current = open;
          }}
        />
      )}
    </div>
  );
}
