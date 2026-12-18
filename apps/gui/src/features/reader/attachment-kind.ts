/**
 * Attachment classification for the bibliography attachment list.
 *
 * The stored `file_format` only distinguishes documents that can be full
 * text (pdf/html/txt) from opaque files ("other"), and records imported
 * before opaque files existed were all labelled "txt". Viewers are
 * therefore chosen from the content type and the file extension, with
 * `file_format` as the fallback.
 */

export type AttachmentKind =
  | "pdf"
  | "text"
  | "image"
  | "table"
  | "media"
  | "file";

export type ClassifiedAttachment = {
  kind: AttachmentKind;
  /** Lower-cased file extension without the dot ("" when unknown). */
  extension: string;
  /** Image files the browser can decode natively. */
  viewable: boolean;
};

const IMAGE_TYPES = /^image\/(png|jpeg|gif|webp|avif|bmp|svg\+xml|x-icon|vnd\.microsoft\.icon)$/i;
const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg", "ico"]);
/** Raster formats browsers cannot decode; offered as downloads only. */
const OPAQUE_IMAGE_EXTENSIONS = new Set(["tif", "tiff", "heic", "heif", "psd", "raw", "dcm"]);
const TABLE_EXTENSIONS = new Set(["csv", "tsv", "tab"]);
const SPREADSHEET_EXTENSIONS = new Set(["xlsx", "xlsm", "xls"]);
/** Binary formats that must never be shown as text. */
const OPAQUE_EXTENSIONS = new Set([
  "ods", "parquet", "feather", "arrow", "db", "sqlite",
  "doc", "docx", "odt", "rtf", "ppt", "pptx", "odp", "pages", "key", "numbers",
  "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "tar", "zst",
  "exe", "dll", "so", "bin", "dat", "dmg", "iso", "jar", "wasm", "class", "o",
  "bam", "sam", "cram", "bcf", "h5", "hdf5", "nc", "mat", "npy", "npz", "pkl", "rds", "rdata", "sav", "dta",
  "fastq", "fq", "bigwig", "bw", "bigbed", "bb", "bam.bai", "bai", "tbi", "crai", "sra",
  "eps", "ps", "ai", "indd", "sketch",
]);
const AUDIO_TYPES = /^audio\//i;
const VIDEO_TYPES = /^video\//i;
const MEDIA_EXTENSIONS = new Set(["mp3", "wav", "ogg", "oga", "m4a", "aac", "flac", "opus", "mp4", "m4v", "webm", "mov", "mkv"]);
const TEXT_TYPES = /^(text\/|application\/(json|xml|x-yaml|yaml|toml|x-sh|x-python|javascript|x-r\+rscript))/i;
const TEXT_EXTENSIONS = new Set(["txt", "rs", "jsx", "tsx", "c", "h", "cpp", "hpp", "java", "go", "rb", "pl", "lua", "bash", "zsh", "nf", "smk", "env", "md", "markdown", "rst", "json", "ndjson", "jsonl", "xml", "yaml", "yml", "toml", "log", "ini", "cfg", "conf", "tsv", "tab", "sql", "r", "py", "sh", "js", "ts", "css", "html", "htm", "tex", "bib", "ris", "csl", "gtf", "gff", "gff3", "bed", "fna", "fa", "fasta", "seq", "cwl", "mjs", "ps1", "bat", "svc", "csv"]);

export function fileExtension(filename: string | null | undefined): string {
  const name = (filename ?? "").split(/[\\/]/).pop() ?? "";
  const match = name.match(/\.([A-Za-z0-9]+)$/);
  return match ? match[1].toLowerCase() : "";
}

export function classifyAttachment(input: {
  contentType?: string | null;
  filename?: string | null;
  /** Stored format tag: "pdf" | "html" | "txt" | "other". */
  fileFormat?: string | null;
}): ClassifiedAttachment {
  const contentType = (input.contentType ?? "").split(";")[0].trim();
  const extension = fileExtension(input.filename);
  const format = (input.fileFormat ?? "").toLowerCase();
  const generic = contentType === "" || contentType === "application/octet-stream";
  const byExtension = generic || contentType === "text/plain";

  if (format === "pdf" || contentType === "application/pdf" || extension === "pdf") {
    return { kind: "pdf", extension, viewable: true };
  }
  if (IMAGE_TYPES.test(contentType) || (byExtension && IMAGE_EXTENSIONS.has(extension))) {
    return { kind: "image", extension, viewable: true };
  }
  if (TABLE_EXTENSIONS.has(extension) || contentType === "text/csv" || contentType === "text/tab-separated-values") {
    return { kind: "table", extension, viewable: true };
  }
  if (SPREADSHEET_EXTENSIONS.has(extension) || contentType === "application/vnd.ms-excel") {
    return { kind: "table", extension: extension || "xls", viewable: true };
  }
  if (AUDIO_TYPES.test(contentType) || VIDEO_TYPES.test(contentType) || (byExtension && MEDIA_EXTENSIONS.has(extension))) {
    return { kind: "media", extension, viewable: true };
  }
  if (OPAQUE_EXTENSIONS.has(extension) || OPAQUE_IMAGE_EXTENSIONS.has(extension) || extension.endsWith(".gz")) {
    return { kind: "file", extension, viewable: false };
  }
  if (format === "html" || format === "txt") return { kind: "text", extension, viewable: true };
  const basename = input.filename?.split(/[\\/]/).pop()?.toLowerCase();
  if (TEXT_TYPES.test(contentType) || (byExtension && (
    TEXT_EXTENSIONS.has(extension) || /^(dockerfile|makefile|readme|license)$/.test(basename ?? "")
  ))) {
    return { kind: "text", extension, viewable: true };
  }
  if (contentType.startsWith("image/")) return { kind: "image", extension, viewable: true };
  return { kind: "file", extension, viewable: false };
}

/** Format tag shown in the attachment list caption (e.g. "XLSX · 12.3 KB"). */
export function formatLabel(classified: ClassifiedAttachment): string {
  return classified.extension ? classified.extension.toUpperCase() : "FILE";
}
