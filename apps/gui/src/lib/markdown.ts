/**
 * Marked-based markdown factory — the legacy pipeline core.
 *
 * Rendering itself moved to Comark (`lib/comark-markdown` base; agent and
 * wiki pipelines live in their features). What remains here:
 *
 *  - `wikiLexer` — the wiki block editor's lossless block splitter; it
 *    needs each top-level block's raw source fragment, which Comark's
 *    compact AST does not preserve.
 *  - `escapeHtml` / `SANITIZE` — reused by the Comark pipelines.
 *
 * KaTeX runs in MathML output mode: the gateway serves the SPA as three
 * embedded text assets, so there are no font files to host — the browser
 * renders `<math>` natively and the original TeX stays in
 * `<semantics><annotation>` (copyable).
 */
import { wikiAttachmentRef, wikiAttachmentUrl } from "./wiki-attachment-ref";
import i18n from "@/i18n";
import katex from "katex";
import { Marked, type Tokens, type Renderer } from "marked";

export function escapeHtml(value: unknown): string {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

// ── math ──────────────────────────────────────────────────────────────

interface MathToken extends Tokens.Generic {
  tex: string;
  displayMode: boolean;
}

interface WikilinkToken extends Tokens.Generic {
  target: string;
  display: string;
}

/**
 * `$$…$$` / `\[…\]` may span lines; `$…$` / `\(…\)` are single-line and
 * must not open or close with whitespace (keeps "$5 and $10" out of the
 * math pipeline).
 */
const MATH_DISPLAY_TOKEN_RE = /^\$\$([\s\S]+?)\$\$/;
const MATH_INLINE_TOKEN_RE = /^\$([^\$\n]+)\$/;
const MATH_DISPLAY_BRACKET_RE = /^\\\[([\s\S]+?)\\\]/;
const MATH_INLINE_PAREN_RE = /^\\\(([\s\S]+?)\\\)/;
const WIKILINK_TOKEN_RE = /^\[\[([^\[\]\n]+)\]\]/;

function mathTokenizer(
  src: string,
  pattern: RegExp,
  name: string,
  displayMode: boolean,
): MathToken | undefined {
  const match = pattern.exec(src);
  if (!match) return undefined;
  const tex = match[1].trim();
  if (!tex) return undefined;
  if (!displayMode && (/^\s/.test(match[1]) || /\s$/.test(match[1]))) {
    return undefined;
  }
  // The token type must equal the extension name — marked resolves the
  // renderer through it.
  return { type: name, raw: match[0], tex, displayMode };
}

function mathRenderer(token: Tokens.Generic): string {
  const math = token as MathToken;
  const cssClass = math.displayMode ? "md-math md-math--display" : "md-math";
  const rendered = katex.renderToString(math.tex, {
    displayMode: math.displayMode,
    throwOnError: false,
    strict: false,
    // The gateway embeds the SPA as text assets — MathML needs no fonts.
    output: "mathml",
  });
  return `<span class="${cssClass}">${rendered}</span>`;
}

const mathExtensions = [
  // Display math must be recognized during block lexing, before Setext
  // headings can consume lines containing only `=` or `-` inside the TeX.
  ...([
    ["math-display-block", MATH_DISPLAY_TOKEN_RE, "$$"],
    ["math-display-bracket-block", MATH_DISPLAY_BRACKET_RE, "\\["],
  ] as const).map(([name, pattern, delimiter]) => ({
    name,
    level: "block" as const,
    start(src: string) {
      const match = (delimiter === "$$" ? /(?:^|\n) {0,3}\$\$/ : /(?:^|\n) {0,3}\\\[/).exec(src);
      return match ? match.index + (match[0].startsWith("\n") ? 1 : 0) : undefined;
    },
    tokenizer(src: string) {
      const indent = /^ {0,3}/.exec(src)![0];
      const token = mathTokenizer(src.slice(indent.length), pattern, name, true);
      if (!token) return undefined;
      return { ...token, raw: indent + token.raw };
    },
    renderer: mathRenderer,
  })),
  {
    name: "math-display",
    level: "inline" as const,
    start(src: string) {
      const index = src.indexOf("$$");
      return index === -1 ? undefined : index;
    },
    tokenizer(src: string) {
      return mathTokenizer(src, MATH_DISPLAY_TOKEN_RE, "math-display", true);
    },
    renderer: mathRenderer,
  },
  {
    // LaTeX bracket display form. Extensions run before marked's escape
    // tokenizer, so `\[…\]` wins; an unclosed `\[` falls through to the
    // escape tokenizer and renders a literal `[`.
    name: "math-display-bracket",
    level: "inline" as const,
    start(src: string) {
      const index = src.indexOf("\\[");
      return index === -1 ? undefined : index;
    },
    tokenizer(src: string) {
      return mathTokenizer(src, MATH_DISPLAY_BRACKET_RE, "math-display-bracket", true);
    },
    renderer: mathRenderer,
  },
  {
    // LaTeX parenthesis inline form.
    name: "math-inline-paren",
    level: "inline" as const,
    start(src: string) {
      const index = src.indexOf("\\(");
      return index === -1 ? undefined : index;
    },
    tokenizer(src: string) {
      return mathTokenizer(src, MATH_INLINE_PAREN_RE, "math-inline-paren", false);
    },
    renderer: mathRenderer,
  },
  {
    name: "math-inline",
    level: "inline" as const,
    start(src: string) {
      const index = src.indexOf("$");
      return index === -1 ? undefined : index;
    },
    tokenizer(src: string) {
      return mathTokenizer(src, MATH_INLINE_TOKEN_RE, "math-inline", false);
    },
    renderer: mathRenderer,
  },
];

// ── wikilinks ─────────────────────────────────────────────────────────

const wikilinkExtension = {
  name: "wikilink",
  level: "inline" as const,
  start(src: string) {
    const index = src.indexOf("[[");
    return index === -1 ? undefined : index;
  },
  tokenizer(src: string): WikilinkToken | undefined {
    const match = WIKILINK_TOKEN_RE.exec(src);
    if (!match) return undefined;
    const pipe = match[1].indexOf("|");
    const target = (pipe === -1 ? match[1] : match[1].slice(0, pipe)).trim();
    const display = (pipe === -1 ? match[1] : match[1].slice(pipe + 1)).trim();
    if (!target) return undefined;
    return { type: "wikilink", raw: match[0], target, display: display || target };
  },
  renderer(token: Tokens.Generic) {
    const link = token as WikilinkToken;
    return `<a data-wikilink="${escapeHtml(link.target)}" class="md-wikilink">${escapeHtml(link.display)}</a>`;
  },
};

// Upload markers are document-local placeholders, replaced by the editor after upload.
const imageUploadExtension = {
  name: "wiki-image-upload",
  level: "block" as const,
  start(src: string) { const index = src.indexOf("<!--wiki-image-upload:"); return index < 0 ? undefined : index; },
  tokenizer(src: string) {
    const match = /^<!--wiki-image-upload:([0-9a-f-]{36})-->[ \t]*(?:\n|$)/i.exec(src);
    return match ? { type: "wiki-image-upload", raw: match[0] } : undefined;
  },
  renderer() { return `<p class="wiki-image-pending" role="status">${i18n.t("workbench:markdown.imagePending")}</p>`; },
};

// ── pipeline factory ──────────────────────────────────────────────────

export interface MarkdownPipeline {
  parse(text: string): string;
  lexer(content: string): Tokens.Generic[];
}

function createMarkdownPipeline(options: { wikilinks?: boolean; entryId?: string } = {}): MarkdownPipeline {
  const md = new Marked();
  md.use({
    gfm: true,
    breaks: true,
    extensions: [
      ...mathExtensions,
      ...(options.wikilinks ? [wikilinkExtension, imageUploadExtension] : []),
    ],
    renderer: {
      ...(options.wikilinks ? { image(this: Renderer, token: Tokens.Image) {
        const alt = token.tokens ? this.parser.parseInline(token.tokens, this.parser.textRenderer) : token.text;
        const ref = wikiAttachmentRef(token.href, options.entryId);
        const src = ref ? wikiAttachmentUrl(ref.entryId, ref.attachmentId) : token.href;
        if (src.startsWith("wiki-attach:")) return `<span class="wiki-image-error">${i18n.t("workbench:markdown.imageInvalid", { alt })}</span>`;
        const desktop = ref && typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
        return `<img${desktop ? "" : ` src="${escapeHtml(src)}"`} alt="${escapeHtml(alt)}"${token.title ? ` title="${escapeHtml(token.title)}"` : ""} loading="lazy" decoding="async"${ref ? ` data-wiki-entry="${escapeHtml(ref.entryId)}" data-wiki-attachment="${escapeHtml(ref.attachmentId)}"` : ""}>`;
      } } : {}),
      // Code shell (language header + copy button) — views wire their own
      // delegated copy handler.
      code(token: Tokens.Code) {
        const language = (token.lang ?? "").trim().split(/\s+/)[0] ?? "";
        return [
          '<div class="md-code">',
          '<div class="md-code-head">',
          `<span>${escapeHtml(language)}</span>`,
          '<button type="button" data-copy-code>Copy</button>',
          "</div>",
          `<pre><code>${escapeHtml(token.text)}</code></pre>`,
          "</div>",
        ].join("");
      },
    },
  });
  return {
    parse: (text) => md.parse(text, { async: false }),
    lexer: (content) => md.lexer(content) as Tokens.Generic[],
  };
}

const SANITIZE = {
  // html for the markdown body, mathMl for KaTeX's `<math>` output.
  // KaTeX also nests the original TeX in <semantics><annotation> — not in
  // DOMPurify's mathMl profile, added back as inert text so the formula
  // source stays copyable.
  USE_PROFILES: { html: true, mathMl: true },
  ADD_TAGS: ["semantics", "annotation"],
};

/**
 * Rendering moved to Comark (`lib/comark-markdown` base, agent and wiki
 * pipelines in their features); this module keeps the marked factory for
 * two remaining consumers:
 *
 *  - `wikiLexer` — the block editor's lossless block splitter needs each
 *    block's raw source fragment; Comark's AST does not preserve it.
 *  - `createMarkdownPipeline` — the deck feature builds on the factory.
 */

/** Block-lexer access for the wiki block editor (lossless splitting). */
const wikiPipeline = createMarkdownPipeline({ wikilinks: true });

export function wikiLexer(content: string): Tokens.Generic[] {
  return wikiPipeline.lexer(content);
}

/** Shared DOMPurify profile (html + mathMl) for the Comark pipelines. */
export { SANITIZE };

/** DOMPurify's default safe URI rules, extended only for the app's internal
 *  resource links (`wiki://ENTRY_ID`, `bib://ARTICLE_ID`). Routed in-app by
 *  `openResourceLink`; without this the sanitizer drops the href. */
export const RESOURCE_LINK_URI_REGEXP =
  /^(?:(?:wiki|bib):\/\/|(?:(?:f|ht)tps?|mailto|tel|callto|sms|cid|xmpp|matrix):|[^a-z]|[a-z+.-]+(?:[^a-z+.-:]|$))/i;
