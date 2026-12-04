/**
 * Character maps and standard-font metrics that PDF.js needs but does not
 * bundle in its code.
 *
 * A PDF with CJK text usually addresses glyphs through a character map
 * (Adobe-GB1, …), and some PDFs name standard fonts such as Helvetica without
 * embedding them. Without these files PDF.js fails to translate those fonts and
 * draws scattered fragments, although the downloaded file is fine.
 *
 * The files ship in `pdfjs-dist` and are bundled by Vite like any other asset,
 * so this works in dev, in the web build and when the GUI is embedded in the
 * daemon. They are fetched on the page rather than inside the worker, because
 * the worker cannot load assets from every scheme the app is served from.
 */

// Packed (binary) CMaps: one per character-map name PDF.js asks for.
const cmaps = import.meta.glob("/node_modules/pdfjs-dist/cmaps/*.bcmap", {
  query: "?url",
  eager: true,
  import: "default",
}) as Record<string, string>;
// Metric files for the standard 14 fonts and a few common extras.
const fonts = import.meta.glob("/node_modules/pdfjs-dist/standard_fonts/*", {
  query: "?url",
  eager: true,
  import: "default",
}) as Record<string, string>;

async function read(files: Record<string, string>, name: string): Promise<Uint8Array> {
  const url = Object.entries(files).find(([path]) => path.endsWith(`/${name}`))?.[1];
  if (!url) throw new Error(`The PDF resource ${name} is not bundled`);
  const response = await fetch(url);
  if (!response.ok)
    throw new Error(`Could not load the PDF resource ${name}: HTTP ${response.status}`);
  return new Uint8Array(await response.arrayBuffer());
}

/** Serves the packed CMaps that ship with PDF.js. */
export class BundledCMapReaderFactory {
  fetch({ name }: { name: string }) {
    return read(cmaps, `${name}.bcmap`).then(cMapData => ({ cMapData, isCompressed: true }));
  }
}

/** Serves the standard-font files that ship with PDF.js. */
export class BundledStandardFontDataFactory {
  fetch({ filename }: { filename: string }) {
    return read(fonts, filename);
  }
}

/** Spread into `getDocument` next to `data`. */
export const bundledPdfAssets = {
  CMapReaderFactory: BundledCMapReaderFactory,
  StandardFontDataFactory: BundledStandardFontDataFactory,
};
