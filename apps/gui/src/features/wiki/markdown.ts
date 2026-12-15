/**
 * Wiki markdown surface — Comark edition.
 *
 * Rendering runs on Comark (`comark` + `@comark/html`) over the shared
 * base in `lib/comark-markdown`, plus wiki-only syntax written as
 * markdown-it parser rules (Comark keeps markdown-it's plugin API). The
 * rules emit `html_inline`/`html_block` tokens, which Comark converts to
 * plain AST nodes — custom *token* types have no AST mapping, but raw
 * HTML passes straight through to the renderer (DOMPurify sanitizes the
 * final document either way):
 *
 *  - `[[wikilink]]` chips — click routing stays in React (delegated
 *    handlers look for `a[data-wikilink]`).
 *  - `<!--wiki-image-upload:uuid-->` markers — document-local placeholders
 *    the block editor replaces after upload.
 *  - an `img` component that rewrites `wiki-attach:` refs to API URLs and
 *    keeps the desktop (Tauri) lazy-load contract.
 *
 * The SiYuan-style block editor model keeps the **marked lexer** from
 * `lib/markdown`: the block splitter needs each top-level block's raw
 * source fragment so "blocks ⇄ content" re-joins losslessly — Comark's
 * AST is a compact semantic tree and does not preserve raw spans, so the
 * lexer stays marked while rendering moves to Comark.
 */
import { useEffect, useState } from "react";
import i18n from "@/i18n";
import { renderHtml } from "@comark/html";
import { defineComarkPlugin, type ElementNode, type MarkdownExitPlugin } from "comark";
import { textContent } from "comark/utils";
import DOMPurify from "dompurify";
import { comarkBasePlugins, comarkBaseComponents } from "@/lib/comark-markdown";
import { escapeHtml, RESOURCE_LINK_URI_REGEXP, SANITIZE, wikiLexer } from "@/lib/markdown";
import { CITATION_AT_START, citationParts, createCitationNumbering } from "./citations";
import { wikiTitleHref } from "@/lib/wiki-reference";
import { wikiAttachmentRef, wikiAttachmentUrl } from "@/lib/wiki-attachment-ref";
type MarkdownExit = Parameters<MarkdownExitPlugin>[0];

// ── wikilinks ─────────────────────────────────────────────────────────

const WIKILINK_SCAN_RE = /\[\[([^\[\]\n]+)\]\]/g;
const WIKILINK_TOKEN_RE = /^\[\[([^\[\]\n]+)\]\]/;

/**
 * `[[target]]` / `[[target|display]]` chips. Registered before `escape`
 * — markdown-exit natively parses `[[…]]` as its inline-span component
 * syntax (`comark_inline_span`), so the rule must run before that too.
 * The display text goes through a `text` token (renderer-escaped); the
 * target is attribute-escaped here since it lands in a raw HTML token.
 */
export const wikilinkPlugin = defineComarkPlugin((asResourceLink = false) => ({
  name: "wikilink",
  markdownItPlugins: [
    (md: MarkdownExit) => {
      md.inline.ruler.before("escape", "wikilink", (state, silent) => {
        const match = WIKILINK_TOKEN_RE.exec(state.src.slice(state.pos, state.posMax));
        if (!match || state.linkLevel > 0) return false;
        const pipe = match[1].indexOf("|");
        const target = (pipe === -1 ? match[1] : match[1].slice(0, pipe)).trim();
        const display = ((pipe === -1 ? match[1] : match[1].slice(pipe + 1)).trim() || target);
        if (!target) return false;
        if (!silent) {
          let token = state.push("html_inline", "", 0);
          const attr = asResourceLink
            ? `href="${escapeHtml(wikiTitleHref(target))}"`
            : `data-wikilink="${escapeHtml(target)}"`;
          token.content = `<a ${attr} class="md-wikilink">`;
          token = state.push("text", "", 0);
          token.content = display;
          token = state.push("html_inline", "", 0);
          token.content = "</a>";
        }
        state.pos += match[0].length;
        return true;
      });
    },
  ],
}));

// ── citations ─────────────────────────────────────────────────────────

/** `[@key]` / `[@k1; @k2]` reference marks. Numbering follows first
 *  appearance within one plugin instance, so callers create one per
 *  document (the agent transcript reuses this plugin). */
export const createCitationPlugin = defineComarkPlugin(() => {
  const numberOf = createCitationNumbering();
  return {
    name: "citation",
    markdownItPlugins: [
      (md: MarkdownExit) => {
        md.inline.ruler.before("escape", "citation", (state, silent) => {
          const match = CITATION_AT_START.exec(state.src.slice(state.pos, state.posMax));
          if (!match || state.linkLevel > 0) return false;
          if (!silent) {
            state.push("html_inline", "", 0).content = '<sup class="md-citation-group">';
            for (const { type, content } of citationParts(match[1], numberOf)) {
              state.push(type, "", 0).content = content;
            }
            state.push("html_inline", "", 0).content = "</sup>";
          }
          state.pos += match[0].length;
          return true;
        });
      },
    ],
  };
});

// Upload markers are document-local placeholders, replaced by the editor after upload.
const IMAGE_UPLOAD_TOKEN_RE = /^<!--wiki-image-upload:([0-9a-f-]{36})-->[ \t]*$/i;

const imageUploadPlugin = defineComarkPlugin(() => ({
  name: "wiki-image-upload",
  markdownItPlugins: [
    (md: MarkdownExit) => {
      md.block.ruler.before("html_block", "wiki_image_upload", (state, startLine, _endLine, silent) => {
        const start = state.bMarks[startLine] + state.tShift[startLine];
        const max = state.eMarks[startLine];
        const match = IMAGE_UPLOAD_TOKEN_RE.exec(state.src.slice(start, max));
        if (!match) return false;
        if (silent) return true;
        const token = state.push("html_block", "", 0);
        token.content = `<p class="wiki-image-pending" role="status">${i18n.t("wiki:images.pending")}</p>`;
        token.map = [startLine, startLine + 1];
        state.line = startLine + 1;
        return true;
      });
    },
  ],
}));

// ── pipeline ──────────────────────────────────────────────────────────

// `defineComarkPlugin` only types a factory: each plugin must be invoked
// to yield the object Comark reads (`markdownItPlugins`). Created per
// render so citation numbering follows first appearance in the document.
const wikiPlugins = () => [...comarkBasePlugins, wikilinkPlugin(), createCitationPlugin(), imageUploadPlugin()];

function wikiComponents(entryId?: string) {
  return {
    ...comarkBaseComponents,
    pre: (node: ElementNode) => {
      const language = String(node[1].language ?? "").toLowerCase();
      return language === "wiki-demo" || language === "wiki-excalidraw"
        ? `<pre><code class="language-${language}">${escapeHtml(textContent(node))}</code></pre>`
        : comarkBaseComponents.pre(node);
    },
    img: ([, attrs]: ElementNode) => {
      const src = String(attrs.src ?? "");
      // Comark keeps the alt's raw source (backslash escapes intact);
      // marked parsed it to plain text — unescape for parity.
      const alt = String(attrs.alt ?? "").replace(/\\([\\!"#$%&'()*+,\-./:;<=>?@[\]^_`{|}~])/g, "$1");
      const title = attrs.title ? ` title="${escapeHtml(String(attrs.title))}"` : "";
      const ref = wikiAttachmentRef(src, entryId);
      const url = ref ? wikiAttachmentUrl(ref.entryId, ref.attachmentId) : src;
      if (url.startsWith("wiki-attach:")) {
        return `<span class="wiki-image-error">${i18n.t("wiki:images.invalidRef", { alt: escapeHtml(alt) })}</span>`;
      }
      const desktop = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
      return `<img${desktop ? "" : ` src="${escapeHtml(url)}"`} alt="${escapeHtml(alt)}"${title} loading="lazy" decoding="async"${ref ? ` data-wiki-entry="${escapeHtml(ref.entryId)}" data-wiki-attachment="${escapeHtml(ref.attachmentId)}"` : ""}>`;
    },
  };
}

/** Render wiki content to sanitized HTML (async — Comark decouples parse
 *  from render, so the renderer returns a promise). */
export async function renderWikiMarkdown(text: string, entryId?: string): Promise<string> {
  const html = await renderHtml(text, {
    plugins: wikiPlugins(),
    components: wikiComponents(entryId),
  });
  const clean = DOMPurify.sanitize(html, {
    ...SANITIZE,
    // Internal resource links (`bib://ARTICLE_ID`, `wiki://ENTRY_ID`) keep
    // their href; the delegated click handler routes them in-app.
    ALLOWED_URI_REGEXP: RESOURCE_LINK_URI_REGEXP,
  });
  return tagResourceLinks(clean);
}

// ── resource links ────────────────────────────────────────────────────

const RESOURCE_LINK_RE = /<a ([^>]*?)href="((?:wiki|bib):\/\/[^"]*)"/gi;

/**
 * Marks internal resource links emitted as ordinary markdown links
 * (`[title](bib://ARTICLE_ID)`) so they get the in-app link style and a
 * tooltip naming the destination. Runs on sanitized HTML, where attribute
 * values are entity-escaped, so the quoted href cannot contain a quote.
 */
export function tagResourceLinks(html: string): string {
  return html.replace(RESOURCE_LINK_RE, (_match, before: string, href: string) => {
    const bib = /^bib:/i.test(href);
    return `<a ${before}class="${bib ? "md-resourcelink md-resourcelink--bib" : "md-resourcelink md-resourcelink--wiki"}" href="${href}" title="${bib ? "打开文献" : "打开词条"}"`;
  });
}

const WIKI_MD_CACHE_MAX = 200;
const wikiMdHtmlCache = new Map<string, string>();

function wikiMdCacheKey(text: string, entryId?: string): string {
  return `${i18n.language}\0${entryId ?? ""}\0${text}`;
}

function writeWikiMdCache(key: string, html: string) {
  if (wikiMdHtmlCache.has(key)) {
    wikiMdHtmlCache.delete(key);
  } else if (wikiMdHtmlCache.size >= WIKI_MD_CACHE_MAX) {
    const oldest = wikiMdHtmlCache.keys().next().value;
    if (oldest !== undefined) wikiMdHtmlCache.delete(oldest);
  }
  wikiMdHtmlCache.set(key, html);
}

/**
 * Stream/async-friendly hook: keeps the last rendered HTML on screen
 * while the next frame renders. Views that scan the rendered DOM
 * (attachment images, wikilink resolution passes) should key their pass
 * on the returned HTML, not the source text.
 */
export function useWikiMarkdown(text: string, entryId?: string): string {
  const key = wikiMdCacheKey(text, entryId);
  const [html, setHtml] = useState(() => wikiMdHtmlCache.get(key) ?? "");
  useEffect(() => {
    const cached = wikiMdHtmlCache.get(key);
    if (cached !== undefined) {
      setHtml(cached);
      return;
    }
    let cancelled = false;
    renderWikiMarkdown(text, entryId).then((next) => {
      writeWikiMdCache(key, next);
      if (!cancelled) setHtml(next);
    });
    return () => {
      cancelled = true;
    };
  }, [key, text, entryId]);
  return html;
}

// ── backlinks / block editor ──────────────────────────────────────────

/** Unique `[[target]]` names in document order (display text ignored). */
export function extractWikiTargets(text: string): string[] {
  const names: string[] = [];
  for (const match of text.matchAll(WIKILINK_SCAN_RE)) {
    const target = match[1].split("|")[0].trim();
    if (target && !names.includes(target)) names.push(target);
  }
  return names;
}

export interface MarkdownBlock {
  key: string;
  raw: string;
  kind: string;
}

let blockSeq = 0;

export function newMarkdownBlock(raw: string, kind = "paragraph"): MarkdownBlock {
  blockSeq += 1;
  return { key: `b${blockSeq}`, raw, kind };
}

/**
 * Split content into top-level markdown blocks. Guarded for losslessness:
 * if the lexer ever drops or rewrites text (unexpected token shape), the
 * whole document degrades to one editable block instead of corrupting it.
 *
 * Stays on the marked lexer (see file header): Comark's AST does not keep
 * raw source fragments, and the editor's blocks must re-join losslessly.
 */
export function splitMarkdownBlocks(content: string): MarkdownBlock[] {
  const tokens = wikiLexer(content);
  const blocks = tokens
    .map((token) => ({ raw: token.raw ?? "", kind: token.type }))
    .filter((block) => block.raw.length > 0)
    .map((block) => newMarkdownBlock(block.raw, block.kind));
  if (blocks.length === 0 || blocks.map((b) => b.raw).join("") !== content) {
    return [newMarkdownBlock(content)];
  }
  return blocks;
}

export function joinMarkdownBlocks(blocks: MarkdownBlock[]): string {
  return blocks.map((block) => block.raw).join("");
}
