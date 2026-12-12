import { useEffect, useRef, useState } from "react";
import { renderHtml } from "@comark/html";
import DOMPurify from "dompurify";
import { comarkBaseComponents, comarkBasePlugins } from "@/lib/comark-markdown";
import { SANITIZE } from "@/lib/markdown";

const STREAM_PARSE_INTERVAL_MS = 100;

async function renderAcpMarkdown(text: string): Promise<string> {
  const html = await renderHtml(text, {
    plugins: [...comarkBasePlugins],
    components: comarkBaseComponents,
  });
  return DOMPurify.sanitize(html, SANITIZE);
}

/** Stream-friendly Markdown hook dedicated to ACP session transcripts. */
export function useAcpMarkdown(text: string, streaming = false): string {
  const [html, setHtml] = useState("");
  const lastParse = useRef(0);

  useEffect(() => {
    if (!text) {
      setHtml("");
      return;
    }
    let cancelled = false;
    const delay = streaming
      ? Math.max(0, STREAM_PARSE_INTERVAL_MS - (Date.now() - lastParse.current))
      : 0;
    const timer = setTimeout(() => {
      if (cancelled) return;
      lastParse.current = Date.now();
      void renderAcpMarkdown(text).then((next) => {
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
