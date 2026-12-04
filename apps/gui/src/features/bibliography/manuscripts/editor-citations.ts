/**
 * Citation support for the manuscript source editor: hover cards, jump to the
 * library record, citekey completion and unresolved-key markers.
 *
 * Jumping opens the article in the library rather than a line in the project:
 * library entries are derived at compile time, so the project has no `.bib`
 * line to land on.
 */
import * as monaco from "monaco-editor";
import { openBibRecordEditor } from "@/features/bibliography/bib-record-opener";
import { gatewayRequest, gatewayRequestOptional } from "@/gateway";
import type { BibArticle, BibDetail } from "@/types";
import {
  bibEntryKeys,
  citationKeys,
  citeContext,
  isLegacyCitekey,
  keyAt,
  type CitationKey,
  legacyCitekeys,
  plainMarkdown,
} from "./citations";

/** What the editor needs to tell a resolvable key from an unresolved one. */
export type CitationScope = {
  /** Articles linked before library citekeys existed. */
  articleIds: string[];
  /** Hand-written `.bib` files of the project. */
  bibContents: string[];
};

type Translate = (key: string, options?: Record<string, unknown>) => string;
type CitekeyHit = {
  citekey: string;
  id: string;
  title: string;
  year: number | null;
  authors: string[];
};

const MARKER_OWNER = "manuscript-citations";
const LINK_CLASS = "manuscript-citation-link";
// Keys per lookup; the server accepts a comma-separated list.
const RESOLVE_CHUNK = 100;

export function attachCitations(
  editor: monaco.editor.IStandaloneCodeEditor,
  model: monaco.editor.ITextModel,
  options: {
    /** Only `.tex` sources cite; `.bib` files are where keys are defined. */
    tex: boolean;
    current: () => { scope: CitationScope; t: Translate };
  },
): () => void {
  const { tex } = options;
  /** citekey → library record, or `null` when the library does not have it. */
  const records = new Map<string, Promise<BibArticle | null>>();
  /** citekey → resolves without the library (hand-written or legacy). */
  const local = new Set<string>();
  const links = editor.createDecorationsCollection();
  const disposables: monaco.IDisposable[] = [];
  let disposed = false;
  let validateTimer: ReturnType<typeof setTimeout> | undefined;
  let hoverPosition: monaco.Position | null = null;

  const record = (key: string): Promise<BibArticle | null> => {
    let pending = records.get(key);
    if (!pending) {
      pending = gatewayRequestOptional<BibDetail>(
        `/bib/articles/${encodeURIComponent(key)}`,
      ).then(detail => detail?.article ?? null);
      records.set(key, pending);
    }
    return pending;
  };

  const keyUnder = (position: monaco.Position) =>
    keyAt(model.getValue(), model.getOffsetAt(position));

  // --- unresolved markers ---------------------------------------------------
  const mark = (unresolved: CitationKey[]) => {
    if (disposed) return;
    monaco.editor.setModelMarkers(
      model,
      MARKER_OWNER,
      unresolved.map(({ key, offset, length }) => ({
        severity: monaco.MarkerSeverity.Error,
        message: options.current().t("manuscripts.source.citeMarker", { key }),
        ...monaco.Range.fromPositions(
          model.getPositionAt(offset),
          model.getPositionAt(offset + length),
        ),
      })),
    );
  };
  const validate = async () => {
    if (!tex) return;
    const text = model.getValue();
    const cited = citationKeys(text);
    if (cited.length === 0) return mark([]);
    const version = model.getVersionId();
    const questioned = new Map<string, CitationKey[]>();
    for (const item of cited)
      if (!local.has(item.key)) {
        const seen = questioned.get(item.key);
        if (seen) seen.push(item);
        else questioned.set(item.key, [item]);
      }
    const unresolved: CitationKey[] = [];
    for (const keys of chunk([...questioned.keys()], RESOLVE_CHUNK)) {
      const { found } = (await gatewayRequest(
        "GET",
        `/bib/manuscripts/citekeys/resolve?keys=${encodeURIComponent(keys.join(","))}`,
      )) as { found: string[] };
      const known = new Set(found);
      for (const key of keys) {
        if (known.has(key)) local.add(key);
        else unresolved.push(...(questioned.get(key) ?? []));
      }
    }
    // The text changed while the lookups were in flight; a newer run owns the markers.
    if (model.getVersionId() !== version || disposed) return;
    mark(unresolved);
  };
  const scheduleValidate = () => {
    clearTimeout(validateTimer);
    validateTimer = setTimeout(() => void validate().catch(() => mark([])), 400);
  };
  if (tex) {
    disposables.push(model.onDidChangeContent(scheduleValidate));
    // Hand-written entries resolve even when the library has never seen the key.
    void (async () => {
      for (const content of options.current().scope.bibContents)
        for (const key of bibEntryKeys(content)) local.add(key);
      for (const key of await legacyCitekeys(options.current().scope.articleIds))
        local.add(key);
      scheduleValidate();
    })();
  }

  // --- hover ----------------------------------------------------------------
  disposables.push(
    monaco.languages.registerHoverProvider("latex", {
      provideHover: async (subject, position) => {
        if (subject !== model) return null;
        const found = keyUnder(position);
        if (!found || isLegacyCitekey(found.key)) return null;
        const { t } = options.current();
        const article = await record(found.key);
        const range = monaco.Range.fromPositions(
          model.getPositionAt(found.offset),
          model.getPositionAt(found.offset + found.length),
        );
        if (!article)
          return {
            range,
            contents: [
              { value: `⚠️ ${t("manuscripts.source.citeHoverMissing", { key: found.key })}` },
            ],
          };
        const authors = (article.authors ?? [])
          .map(author => author.last_name ?? author.name ?? "")
          .filter(Boolean);
        return {
          range,
          contents: [
            {
              value: [
                `**${plainMarkdown(article.title || found.key)}**`,
                [plainMarkdown(authors.slice(0, 3).join(", ")), article.year].filter(Boolean).join(" · "),
                `\`${found.key}\``,
              ].join("\n\n"),
            },
            { value: t("manuscripts.source.citeOpenHint") },
          ],
        };
      },
    }),
  );

  // --- jump to the library record -------------------------------------------
  const goTo = async (position: monaco.Position) => {
    const found = keyUnder(position);
    if (!found || isLegacyCitekey(found.key)) return;
    const article = await record(found.key);
    if (article && !disposed) openBibRecordEditor({ articleId: article.id });
  };
  const linkAt = (position: monaco.Position | null) => {
    if (!position) return null;
    const found = keyUnder(position);
    return found && !isLegacyCitekey(found.key) ? found : null;
  };
  const refreshLink = () => {
    const found =
      keysDown.has("Control") || keysDown.has("Meta") || keysDown.has("pointer")
        ? linkAt(hoverPosition)
        : null;
    links.set(
      found
        ? [
            {
              range: monaco.Range.fromPositions(
                model.getPositionAt(found.offset),
                model.getPositionAt(found.offset + found.length),
              ),
              options: { inlineClassName: LINK_CLASS },
            },
          ]
        : [],
    );
  };
  const keysDown = new Set<string>();
  if (tex) {
    disposables.push(
      editor.onMouseDown(event => {
        if (
          event.event.leftButton &&
          (event.event.ctrlKey || event.event.metaKey) &&
          event.target.type === monaco.editor.MouseTargetType.CONTENT_TEXT &&
          event.target.position
        )
          void goTo(event.target.position);
      }),
      editor.onMouseMove(event => {
        hoverPosition =
          event.target.type === monaco.editor.MouseTargetType.CONTENT_TEXT
            ? event.target.position!
            : null;
        // The event carries the modifier directly, which is more reliable than
        // tracked key state when focus sits outside the editor.
        event.event.ctrlKey || event.event.metaKey
          ? keysDown.add("pointer")
          : keysDown.delete("pointer");
        refreshLink();
      }),
      editor.onMouseLeave(() => {
        hoverPosition = null;
        refreshLink();
      }),
    );
    // `addCommand` returns nothing when the keybinding cannot be registered.
    disposables.push(
      editor.addAction({
        id: "manuscript.gotoCitation",
        label: "Go to Cited Article",
        keybindings: [monaco.KeyCode.F12],
        contextMenuGroupId: "navigation",
        run: target => void goTo(target.getPosition()!),
      }),
    );
    // Ctrl/Cmd is what turns a hover into a link. Track it on the window so the
    // link also works when the editor does not hold keyboard focus.
    const node = window;
    const track = (event: KeyboardEvent, down: boolean) => {
      const name = event.ctrlKey ? "Control" : event.metaKey ? "Meta" : null;
      if (name) down ? keysDown.add(name) : keysDown.delete(name);
      refreshLink();
    };
    const onKeyDown = (event: KeyboardEvent) => track(event, true);
    const onKeyUp = (event: KeyboardEvent) => track(event, false);
    node.addEventListener("keydown", onKeyDown);
    node.addEventListener("keyup", onKeyUp);
    disposables.push({
      dispose: () => {
        node.removeEventListener("keydown", onKeyDown);
        node.removeEventListener("keyup", onKeyUp);
      },
    });
  }

  // --- citekey completion -----------------------------------------------------
  if (tex)
    disposables.push(
      monaco.languages.registerCompletionItemProvider("latex", {
        triggerCharacters: ["{", ","],
        provideCompletionItems: async (subject, position) => {
          if (subject !== model) return { suggestions: [] };
          const offset = model.getOffsetAt(position);
          const context = citeContext(model.getValue(), offset);
          if (!context) return { suggestions: [] };
          const hits = (await gatewayRequest(
            "GET",
            `/bib/manuscripts/citekeys/search?q=${encodeURIComponent(context.prefix)}&limit=20`,
          )) as CitekeyHit[];
          if (disposed) return { suggestions: [] };
          const start = model.getPositionAt(offset - context.prefix.length);
          const range = {
            startLineNumber: start.lineNumber,
            startColumn: start.column,
            endLineNumber: position.lineNumber,
            endColumn: position.column,
          };
          return {
            suggestions: hits.map(hit => ({
              label: hit.citekey,
              kind: monaco.languages.CompletionItemKind.Reference,
              detail: [hit.title, hit.year].filter(Boolean).join(" · "),
              documentation: hit.authors.join(", "),
              insertText: hit.citekey,
              filterText: hit.citekey,
              range,
            })),
          };
        },
      }),
    );

  return () => {
    disposed = true;
    clearTimeout(validateTimer);
    links.clear();
    monaco.editor.setModelMarkers(model, MARKER_OWNER, []);
    for (const disposable of disposables) disposable.dispose();
  };
}


function chunk<T>(items: T[], size: number): T[][] {
  const out: T[][] = [];
  for (let at = 0; at < items.length; at += size) out.push(items.slice(at, at + size));
  return out;
}
