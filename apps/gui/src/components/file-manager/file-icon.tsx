// Compact monochrome file/folder icons matching Orca's explorer density.
import type { CSSProperties } from "react";
import {
  File,
  FileArchive,
  FileAudio,
  FileCode2,
  FileImage,
  FileJson,
  FileSpreadsheet,
  FileText,
  FileVideo,
  Folder,
  FolderOpen,
  type LucideIcon,
} from "lucide-react";
import { cn } from "@/lib/utils";

const CODE_EXT = new Set([
  "js",
  "mjs",
  "cjs",
  "ts",
  "tsx",
  "jsx",
  "py",
  "rs",
  "go",
  "java",
  "c",
  "cc",
  "cpp",
  "h",
  "hpp",
  "rb",
  "php",
  "sh",
  "bash",
  "zsh",
  "sql",
  "html",
  "css",
  "scss",
  "vue",
  "svelte",
]);
const DATA_EXT = new Set(["csv", "tsv", "xls", "xlsx", "parquet", "h5", "h5ad"]);
const TEXT_EXT = new Set(["md", "mdx", "txt", "log", "rst", "tex", "pdf", "doc", "docx", "ppt", "pptx"]);
const IMAGE_EXT = new Set(["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif", "tif", "tiff"]);
const ARCHIVE_EXT = new Set(["zip", "tar", "gz", "bz2", "xz", "7z", "rar"]);
const VIDEO_EXT = new Set(["mp4", "mov", "avi", "mkv", "webm"]);
const AUDIO_EXT = new Set(["mp3", "wav", "flac", "m4a", "ogg"]);

function extensionOf(path: string): string {
  const name = path.split("/").pop() ?? path;
  const idx = name.lastIndexOf(".");
  return idx <= 0 ? "" : name.slice(idx + 1).toLowerCase();
}

function iconForFile(path: string): { icon: LucideIcon; tone: string } {
  const ext = extensionOf(path);
  if (ext === "json" || ext === "jsonl" || ext === "ndjson" || ext === "yaml" || ext === "yml" || ext === "toml") {
    return { icon: FileJson, tone: "text-amber-500/80" };
  }
  if (DATA_EXT.has(ext)) return { icon: FileSpreadsheet, tone: "text-emerald-500/80" };
  if (CODE_EXT.has(ext)) return { icon: FileCode2, tone: "text-sky-500/80" };
  if (IMAGE_EXT.has(ext)) return { icon: FileImage, tone: "text-violet-500/80" };
  if (ARCHIVE_EXT.has(ext)) return { icon: FileArchive, tone: "text-orange-500/80" };
  if (VIDEO_EXT.has(ext)) return { icon: FileVideo, tone: "text-pink-500/80" };
  if (AUDIO_EXT.has(ext)) return { icon: FileAudio, tone: "text-rose-500/80" };
  if (TEXT_EXT.has(ext)) return { icon: FileText, tone: "text-muted-foreground" };
  return { icon: File, tone: "text-muted-foreground" };
}

export function FileEntryIcon(props: {
  path: string;
  isDir: boolean;
  open?: boolean;
  className?: string;
  style?: CSSProperties;
}) {
  if (props.isDir) {
    const Icon = props.open ? FolderOpen : Folder;
    return (
      <Icon
        aria-hidden
        className={cn("size-3.5 shrink-0 text-muted-foreground", props.className)}
        style={props.style}
      />
    );
  }
  const { icon: Icon, tone } = iconForFile(props.path);
  return (
    <Icon
      aria-hidden
      className={cn("size-3.5 shrink-0", tone, props.className)}
      style={props.style}
    />
  );
}
