import { createSerializedMarkdownParser, type ComarkPlugin, type Node } from "comark";
import { textContent } from "comark/utils";
import { renderHtmlFromDocument } from "@comark/html";
import { comarkBaseComponents, comarkBasePlugins } from "@/lib/comark-markdown";
import { createCitationPlugin } from "@/features/wiki/markdown";
import { sanitizeAgentHtml } from "./agent-markdown";

export type ResponsePart = { kind: "markdown" | "mathviz" | "mathviz-pending" | "wiki-demo" | "wiki-demo-pending" | "legacy-ui"; content: string };

const fenceLanguage = (node: Node | undefined) =>
  Array.isArray(node) && node[0] === "pre" ? String(node[1].language ?? "").toLowerCase() : "";
const closingFence = /^ {0,3}(`{3,}|~{3,})[ \t]*\r?$/;

// Comark may withhold a delimiter at the end of the stream from its parser.
// Check the original reply tail as well as the parsed fence's source range.
const mathFenceProgress: ComarkPlugin<{ mathFence?: { marker: string; closed: boolean } }> = {
  name: "math-fence-progress",
  post({ tree, tokens, markdown }) {
    const language = fenceLanguage(tree.nodes.at(-1));
    if (language !== "mathviz" && language !== "wiki-demo") return;
    const token = tokens.at(-1);
    if (token?.type !== "fence" || !token.map) return;
    const end = markdown.split("\n")[token.map[1] - 1]?.match(closingFence)?.[1];
    tree.meta.mathFence = { marker: token.markup, closed: Boolean(end?.startsWith(token.markup)) };
  },
};

export function createResponseParser() {
  // A parser per message keeps reusable nodes from unrelated streams separate.
  const parse = createSerializedMarkdownParser({ plugins: [...comarkBasePlugins, createCitationPlugin(), mathFenceProgress] });
  return async (text: string, streaming: boolean): Promise<ResponsePart[]> => {
    const document = await parse(text, { streaming });
    const parts: ResponsePart[] = [];
    const fence = document.meta.mathFence;
    let pendingMathFence = false;
    if (streaming && fence && !fence.closed) {
      const trimmed = text.trimEnd();
      const closing = trimmed.slice(trimmed.lastIndexOf("\n") + 1).match(closingFence)?.[1];
      pendingMathFence = !closing?.startsWith(fence.marker);
    }
    let prose: Node[] = [];
    const flush = async () => {
      if (!prose.length) return;
      const html = await renderHtmlFromDocument({ ...document, nodes: prose }, { components: comarkBaseComponents });
      parts.push({ kind: "markdown", content: sanitizeAgentHtml(html) });
      prose = [];
    };
    for (const [index, node] of document.nodes.entries()) {
      const language = fenceLanguage(node);
      if (language === "mathviz" || language === "wiki-demo") {
        await flush();
        const pending = index === document.nodes.length - 1 && pendingMathFence;
        parts.push({ kind: pending ? `${language}-pending` : language, content: textContent(node) });
      } else if (language === "generative-ui") {
        await flush();
        parts.push({ kind: "legacy-ui", content: textContent(node) });
      } else prose.push(node);
    }
    await flush();
    return parts;
  };
}
