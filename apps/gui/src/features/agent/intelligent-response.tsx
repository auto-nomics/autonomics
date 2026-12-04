import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { createResponseParser, type ResponsePart } from "./intelligent-response-parser";
import { MathVisualizationBlock } from "./math-visualization/view";
import { WikiDemoBlock } from "@/features/wiki/demo-attachment";

export function IntelligentResponse({ text, streaming, fallback }: { text: string; streaming: boolean; fallback: ReactNode }) {
  const { t } = useTranslation("agent");
  const parse = useMemo(createResponseParser, []);
  const [snapshot, setSnapshot] = useState<{ source: string; parts: ResponsePart[] } | null>(null);
  useEffect(() => {
    let cancelled = false;
    // Coalesce token bursts into a frame, including Comark's unfinished fences.
    const frame = requestAnimationFrame(() => {
      void parse(text, streaming).then(parts => {
        if (!cancelled) setSnapshot({ source: text, parts });
      }).catch(error => {
        console.error("Response parsing failed", error);
        if (!cancelled) setSnapshot(null);
      });
    });
    return () => { cancelled = true; cancelAnimationFrame(frame); };
  }, [parse, text, streaming]);
  const parts = snapshot && text.startsWith(snapshot.source) ? snapshot.parts : null;
  if (!parts) return fallback;
  return <div className="min-w-0 space-y-3">{parts.map((part, index) => {
    if (part.kind === "markdown") return <div key={index} className={`md${streaming ? " md-streaming" : ""}`} dangerouslySetInnerHTML={{ __html: part.content }} />;
    if (part.kind === "mathviz") return <MathVisualizationBlock key={index} source={part.content} />;
    if (part.kind === "wiki-demo") return <WikiDemoBlock key={index} source={part.content} />;
    if (part.kind === "wiki-demo-pending") {
      return <p key={index} role="status" className="rounded-md border p-3 text-sm text-muted-foreground">{t("wiki:demo.loading")}</p>;
    }
    if (part.kind === "mathviz-pending") {
      return <p key={index} role="status" className="rounded-md border p-3 text-sm text-muted-foreground">{t("mathVisualization.preparing")}</p>;
    }
    return (
      <details key={index} className="min-w-0 space-y-2 rounded-md border p-3 text-sm">
        <summary className="cursor-pointer text-muted-foreground">{t("mathVisualization.legacySource")}</summary>
        <pre className="whitespace-pre-wrap break-words text-xs">{part.content}</pre>
      </details>
    );
  })}</div>;
}
