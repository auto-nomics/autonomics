import type { PDFDocumentProxy } from "pdfjs-dist";
import type { SynctexLocation } from "./synctex";

type TextRun = {
  text: string;
  page: number;
  x: number;
  y: number;
  width: number;
  height: number;
  ascent: number;
};

const pageText = new WeakMap<PDFDocumentProxy, Map<number, Promise<TextRun[]>>>();

function normalize(text: string): string {
  return text.normalize("NFKC").toLowerCase().replace(/[^\p{L}\p{N}\p{M}]/gu, "");
}

function readPage(document: PDFDocumentProxy, number: number): Promise<TextRun[]> {
  let pages = pageText.get(document);
  if (!pages) {
    pages = new Map();
    pageText.set(document, pages);
  }
  const cached = pages.get(number);
  if (cached) return cached;
  const pending = document.getPage(number).then(async (page) => {
    const { items, styles } = await page.getTextContent();
    const viewport = page.getViewport({ scale: 1 });
    return items.flatMap((item) => {
      if (!("str" in item) || !item.width || !item.height) return [];
      const text = normalize(item.str);
      if (!text) return [];
      const [x, y] = viewport.convertToViewportPoint(item.transform[4], item.transform[5]);
      return [{
        text,
        page: number,
        x,
        y,
        width: item.width,
        height: item.height,
        ascent: styles[item.fontName]?.ascent ?? 0.8,
      }];
    });
  });
  pages.set(number, pending);
  return pending;
}

/** Match literal source text in the rendered glyph runs. SyncTeX helps
 * disambiguate repeated phrases, whose line tags can point at nearby boxes. */
export async function locateSelectedText(
  document: PDFDocumentProxy,
  source: string,
  anchors: SynctexLocation[],
): Promise<SynctexLocation[]> {
  const phrases = source
    .replace(/(^|[^\\])%[^\n]*/g, "$1")
    .split(/\\[a-z]*cite[a-z]*\*?(?:\s*\[[^\]]*\])*\s*\{[^}]*\}|\n\s*\n/gi)
    .map((part) => normalize(part.replace(/\\[a-z]+\*?/gi, "")))
    .filter(Boolean);
  if (!phrases.length) return [];

  const first = anchors[0]?.page ?? 1;
  const last = anchors.at(-1)?.page ?? document.numPages;
  const start = Math.max(1, first - 1);
  const end = Math.min(document.numPages, last + 1);
  if (end < start) return [];
  const visible = (await Promise.all(
    Array.from({ length: end - start + 1 }, (_, index) => readPage(document, start + index)),
  )).flat();

  let text = "";
  const runs = visible.map((run) => {
    const start = text.length;
    text += run.text;
    return { ...run, start, end: text.length };
  });
  const marks: SynctexLocation[] = [];
  let previousEnd = 0;
  for (const phrase of phrases) {
    let best = -1;
    let distance = Infinity;
    let runIndex = 0;
    for (let at = text.indexOf(phrase, previousEnd); at >= 0; at = text.indexOf(phrase, at + 1)) {
      while (runs[runIndex].end <= at) runIndex++;
      const run = runs[runIndex];
      const score = anchors[0]
        ? Math.abs(run.page - first) * 10000 + Math.abs(run.y - anchors[0].y)
        : 0;
      if (score < distance) {
        best = at;
        distance = score;
      }
    }
    if (best < 0) continue;
    previousEnd = best + phrase.length;
    for (const run of runs) {
      if (run.end <= best) continue;
      if (run.start >= previousEnd) break;
      const left = Math.max(best - run.start, 0) / run.text.length;
      const right = Math.min(previousEnd - run.start, run.text.length) / run.text.length;
      marks.push({
        page: run.page,
        line: 0,
        x: run.x + run.width * left,
        y: run.y,
        width: run.width * (right - left),
        height: run.height * run.ascent,
        depth: run.height * (1 - run.ascent),
      });
    }
  }
  return marks;
}
