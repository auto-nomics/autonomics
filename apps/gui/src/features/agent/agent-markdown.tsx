/**
 * Agent transcript rendering — Comark edition.
 *
 * The agent message pipeline runs on Comark (`comark` + `@comark/html`),
 * decoupling parsing from rendering; the shared math/breaks/code-shell
 * base lives in `lib/comark-markdown`. Output is sanitized through the
 * same DOMPurify profile as `lib/markdown`.
 */
import { useContext, useEffect, useRef, useState, type MouseEvent } from "react";
import type { ComarkPlugin } from "comark";
import { renderHtml } from "@comark/html";
import DOMPurify from "dompurify";
import { comarkBasePlugins, comarkBaseComponents } from "@/lib/comark-markdown";
import { RESOURCE_LINK_URI_REGEXP, SANITIZE } from "@/lib/markdown";
import { createCitationPlugin, wikilinkPlugin } from "@/features/wiki/markdown";

import { AgentFileLinks, AgentLinkCard } from "./agent-link-card";

export const fileLinkPlugin: ComarkPlugin = {
  name: "agent-file-links",
  markdownItPlugins: [
    (md: { validateLink: (href: string) => boolean }) => {
      const validateLink = md.validateLink.bind(md);
      md.validateLink = (href) => /^file:\/\//i.test(href) || validateLink(href);
    },
  ],
};

/** Render an assistant message to sanitized HTML (async — Comark decouples
 *  parse from render, so the renderer returns a promise). `[@citekey]`
 *  groups become the wiki's library citation marks; the plugin is made per
 *  message so reference numbers start at 1 for each message. */
export async function renderAgentMarkdown(text: string): Promise<string> {
  const html = await renderHtml(text, {
    plugins: [...comarkBasePlugins, fileLinkPlugin, wikilinkPlugin(true), createCitationPlugin()],
    components: comarkBaseComponents,
  });
  return sanitizeAgentHtml(html);
}

const agentSanitizer = DOMPurify();
agentSanitizer.addHook("uponSanitizeAttribute", (node, attribute) => {
  if (node.nodeName !== "A" || attribute.attrName !== "href") return;
  if (/^(?:file:\/\/|[a-z]:[/\\]|[\w.-]+\.[\w-]+:\d+(?::\d+)?$)/i.test(attribute.attrValue)) {
    // Route file URLs through the transcript without exposing a browser file navigation.
    node.setAttribute("data-agent-file-link", attribute.attrValue);
    attribute.attrValue = "#";
  }
});

export function sanitizeAgentHtml(html: string): string {
  return agentSanitizer.sanitize(html, {
    ...SANITIZE,
    // DOMPurify default safe URI rules, extended only for internal resources.
    ALLOWED_URI_REGEXP: RESOURCE_LINK_URI_REGEXP,
  });
}

/** While `streaming`, re-parse at most this often (ms); each token still
 *  re-runs the effect, but only the latest text gets parsed. Non-streaming
 *  renders (history loads, edits) parse immediately. */
const STREAM_PARSE_INTERVAL = 100;

/**
 * Stream-friendly hook: keeps the last rendered HTML on screen while the
 * next frame renders, so streaming updates never blank the message. While
 * streaming, parses are trailing-throttled — a full Comark re-parse per
 * token (plus the innerHTML swap and its reflow) dominated the render
 * budget on multi-agent streams.
 */
export function useAgentMarkdown(text: string, streaming = false): string {
  const [html, setHtml] = useState("");
  const lastParse = useRef(0);
  useEffect(() => {
    let cancelled = false;
    const delay = streaming
      ? Math.max(0, STREAM_PARSE_INTERVAL - (Date.now() - lastParse.current))
      : 0;
    const timer = setTimeout(() => {
      if (cancelled) return;
      lastParse.current = Date.now();
      renderAgentMarkdown(text).then((next) => {
        if (!cancelled) setHtml(next);
      });
    }, delay);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [text, streaming]);
  return html;
}

export function AgentMarkdownBody({ html, className }: { html: string; className: string }) {
  const resolveFileLink = useContext(AgentFileLinks);
  const [selected, setSelected] = useState<{ anchor: HTMLAnchorElement; html: string }>();
  if (selected && selected.html !== html) setSelected(undefined);
  const anchor = selected?.anchor;
  const href = anchor?.dataset.agentFileLink ?? anchor?.getAttribute("href");
  const file = href ? resolveFileLink?.(href) ?? (
    anchor?.dataset.agentFileLink !== undefined ? { address: href } : undefined
  ) : undefined;

  function activateLink(event: MouseEvent<HTMLDivElement>) {
    if (event.defaultPrevented) return;
    const link = event.target instanceof Element ? event.target.closest("a[href]") : null;
    if (!(link instanceof HTMLAnchorElement) || !event.currentTarget.contains(link)) return;
    event.preventDefault();
    setSelected({ anchor: link, html });
  }

  return (<>
    <div
      className={className}
      onClick={activateLink}
      onAuxClick={(event) => { if (event.button === 1) activateLink(event); }}
      dangerouslySetInnerHTML={{ __html: html }}
    />
    {anchor && <AgentLinkCard anchor={anchor} file={file} onClose={() => setSelected(undefined)} />}
  </>);
}
