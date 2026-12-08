/**
 * Character maps, standard-font metrics and WASM decoders loaded by PDF.js.
 *
 * A PDF with CJK text usually addresses glyphs through a character map
 * (Adobe-GB1, …), and some PDFs name standard fonts such as Helvetica without
 * embedding them. Without these files PDF.js fails to translate those fonts and
 * draws scattered fragments, although the downloaded file is fine.
 *
 * Vite inlines the files from `pdfjs-dist` so the gateway can serve the GUI
 * from its embedded bundle. The page fetches these resources on behalf of
 * the worker so the same code works across web and desktop URL schemes.
 */

// Packed (binary) CMaps: one per character-map name PDF.js asks for.
const cmaps = import.meta.glob("/node_modules/pdfjs-dist/cmaps/*.bcmap", {
  query: "?url&inline",
  eager: true,
  import: "default",
}) as Record<string, string>;
// Metric files for the standard 14 fonts and a few common extras.
const fonts = import.meta.glob("/node_modules/pdfjs-dist/standard_fonts/*", {
  query: "?url&inline",
  eager: true,
  import: "default",
}) as Record<string, string>;

const wasm = import.meta.glob("/node_modules/pdfjs-dist/wasm/*.wasm", {
  query: "?url&inline",
  eager: true,
  import: "default",
}) as Record<string, string>;

const filesByKind: Record<string, Record<string, string>> = {
  cMapUrl: cmaps,
  standardFontDataUrl: fonts,
  wasmUrl: wasm,
};

/** Serves binary PDF.js resources from the embedded frontend bundle. */
class BundledPdfBinaryDataFactory {
  async fetch({ kind, filename }: { kind: string; filename: string }): Promise<Uint8Array> {
    const url = Object.entries(filesByKind[kind] ?? {}).find(([path]) => path.endsWith(`/${filename}`))?.[1];
    if (!url) throw new Error(`The PDF resource ${filename} is not bundled`);
    const response = await fetch(url);
    if (!response.ok)
      throw new Error(`Could not load the PDF resource ${filename}: HTTP ${response.status}`);
    return new Uint8Array(await response.arrayBuffer());
  }
}

export const bundledPdfAssets = {
  BinaryDataFactory: BundledPdfBinaryDataFactory,
  cMapPacked: true,
  useWorkerFetch: false,
};
