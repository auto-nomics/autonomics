// Reader domain public surface: attachment readers opened from the library
// view. Everything else (annotation inspectors, reading mode, note composer)
// is internal to this domain.
import "./i18n";
export { openPdfReader, type PdfReaderHandle } from "./open-pdf-reader";
export { openTxtReader, type TxtReaderHandle } from "./txt-reader";
export type { ReaderSearchTarget } from "./reader-target";
export { registerReaderOpener, hasReaderOpener, openReaderEditor, type ReaderEditorSpec } from "./reader-opener";

export { classifyAttachment, type ClassifiedAttachment } from "./attachment-kind";
export { DelimitedFileViewer, LoadedFileViewer } from "./attachment-viewer";
