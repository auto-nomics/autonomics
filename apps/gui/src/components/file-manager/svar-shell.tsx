// Shared SVAR React File Manager shell: bundles the icon font locally (100%
// offline), syncs Willow / WillowDark with Autonomics' `.dark` class, supplies
// idiomatic English and Chinese locales, and renders crisp local SVG icons for
// every file type without hitting external CDNs.
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Locale } from "@svar-ui/react-core";
import { Willow, WillowDark, type FilePreview } from "@svar-ui/react-filemanager";
import "@svar-ui/react-filemanager/all.css";
import "./svar-icons/wx-icons.css";
import "./svar-shell.css";

/** Tracks Autonomics' `.dark` class on `<html>` so SVAR switches themes live. */
export function useIsDarkTheme(): boolean {
  const [dark, setDark] = useState(() =>
    typeof document !== "undefined" && document.documentElement.classList.contains("dark"),
  );
  useEffect(() => {
    if (typeof document === "undefined") return;
    const root = document.documentElement;
    const sync = () => setDark(root.classList.contains("dark"));
    sync();
    const observer = new MutationObserver(sync);
    observer.observe(root, { attributes: true, attributeFilter: ["class"] });
    return () => observer.disconnect();
  }, []);
  return dark;
}

function buildLocaleWords(lang: string, rootLabel: string) {
  if (lang.toLowerCase().startsWith("zh")) {
    return {
      filemanager: {
        "My files": rootLabel,
        "Add New": "新建",
        Ok: "确定",
        Cancel: "取消",
        "Delete files": "删除文件",
        Files: "文件",
        Folder: "文件夹",
        "Back to parent folder": "返回上级文件夹",
        Information: "详情",
        Found: "找到",
        "Are you sure you want to delete these items:": "确定要删除以下项目吗：",
        "Enter file name": "输入文件名",
        "Enter folder name": "输入文件夹名称",
        Result: "结果",
        Search: "搜索",
        "Search results in": "搜索结果：",
        "Add new file": "新建文件",
        "Add new folder": "新建文件夹",
        "Upload file": "上传文件",
        Size: "大小",
        Name: "名称",
        Type: "类型",
        Date: "修改时间",
        Rename: "重命名",
        Cut: "剪切",
        Delete: "删除",
        Copy: "复制",
        Paste: "粘贴",
        Download: "下载",
        Count: "项目数",
        folder: "个文件夹",
        folders: "个文件夹",
        file: "个文件",
        files: "个文件",
        "Multiple files": "多个项目",
        multiple: "多选",
        Preview: "预览",
        of: "/",
        used: "已用",
        "Select file or folder to view details": "选择文件或文件夹查看详情",
        "Looks like nothing is here": "当前目录为空",
        "Unknown file": "未知文件",
        "A miniature file preview": "文件预览",
      },
    };
  }
  return {
    filemanager: {
      "My files": rootLabel,
      "Add New": "Add New",
      Ok: "OK",
      Cancel: "Cancel",
      "Delete files": "Delete files",
      Files: "Files",
      Folder: "Folder",
      "Back to parent folder": "Back to parent folder",
      Information: "Information",
      Found: "Found",
      "Are you sure you want to delete these items:": "Are you sure you want to delete these items:",
      "Enter file name": "Enter file name",
      "Enter folder name": "Enter folder name",
      Result: "Result",
      Search: "Search",
      "Search results in": "Search results in",
      "Add new file": "New file",
      "Add new folder": "New folder",
      "Upload file": "Upload file",
      Size: "Size",
      Name: "Name",
      Type: "Type",
      Date: "Date",
      Rename: "Rename",
      Cut: "Cut",
      Delete: "Delete",
      Copy: "Copy",
      Paste: "Paste",
      Download: "Download",
      Count: "Count",
      folder: "folder",
      folders: "folders",
      file: "file",
      files: "files",
      "Multiple files": "Multiple items",
      multiple: "multiple",
      Preview: "Preview",
      of: "of",
      used: "used",
      "Select file or folder to view details": "Select a file or folder to view details",
      "Looks like nothing is here": "This folder is empty",
      "Unknown file": "Unknown file",
      "A miniature file preview": "File preview",
    },
  };
}

interface IconSpec {
  label: string;
  accent: string;
  tint: string;
}

const EXT_SPECS: Record<string, IconSpec> = {
  pdf: { label: "PDF", accent: "#dc2626", tint: "#fef2f2" },
  csv: { label: "CSV", accent: "#16a34a", tint: "#f0fdf4" },
  tsv: { label: "TSV", accent: "#16a34a", tint: "#f0fdf4" },
  xls: { label: "XLS", accent: "#15803d", tint: "#f0fdf4" },
  xlsx: { label: "XLS", accent: "#15803d", tint: "#f0fdf4" },
  doc: { label: "DOC", accent: "#2563eb", tint: "#eff6ff" },
  docx: { label: "DOC", accent: "#2563eb", tint: "#eff6ff" },
  ppt: { label: "PPT", accent: "#ea580c", tint: "#fff7ed" },
  pptx: { label: "PPT", accent: "#ea580c", tint: "#fff7ed" },
  md: { label: "MD", accent: "#0284c7", tint: "#f0f9ff" },
  txt: { label: "TXT", accent: "#475569", tint: "#f8fafc" },
  log: { label: "LOG", accent: "#64748b", tint: "#f8fafc" },
  json: { label: "JSON", accent: "#ca8a04", tint: "#fefce8" },
  yaml: { label: "YML", accent: "#d97706", tint: "#fffbeb" },
  yml: { label: "YML", accent: "#d97706", tint: "#fffbeb" },
  toml: { label: "TOML", accent: "#9333ea", tint: "#faf5ff" },
  xml: { label: "XML", accent: "#c2410c", tint: "#fff7ed" },
  py: { label: "PY", accent: "#2563eb", tint: "#eff6ff" },
  ipynb: { label: "NB", accent: "#ea580c", tint: "#fff7ed" },
  rs: { label: "RS", accent: "#c2410c", tint: "#fff7ed" },
  ts: { label: "TS", accent: "#2563eb", tint: "#eff6ff" },
  tsx: { label: "TSX", accent: "#0284c7", tint: "#f0f9ff" },
  js: { label: "JS", accent: "#ca8a04", tint: "#fefce8" },
  jsx: { label: "JSX", accent: "#0284c7", tint: "#f0f9ff" },
  r: { label: "R", accent: "#1d4ed8", tint: "#eff6ff" },
  sh: { label: "SH", accent: "#16a34a", tint: "#f0fdf4" },
  sql: { label: "SQL", accent: "#7c3aed", tint: "#f5f3ff" },
  html: { label: "HTML", accent: "#ea580c", tint: "#fff7ed" },
  css: { label: "CSS", accent: "#0284c7", tint: "#f0f9ff" },
  png: { label: "PNG", accent: "#7c3aed", tint: "#f5f3ff" },
  jpg: { label: "JPG", accent: "#7c3aed", tint: "#f5f3ff" },
  jpeg: { label: "JPG", accent: "#7c3aed", tint: "#f5f3ff" },
  webp: { label: "IMG", accent: "#7c3aed", tint: "#f5f3ff" },
  gif: { label: "GIF", accent: "#9333ea", tint: "#faf5ff" },
  svg: { label: "SVG", accent: "#d97706", tint: "#fffbeb" },
  zip: { label: "ZIP", accent: "#b45309", tint: "#fffbeb" },
  tar: { label: "TAR", accent: "#b45309", tint: "#fffbeb" },
  gz: { label: "GZ", accent: "#b45309", tint: "#fffbeb" },
  parquet: { label: "PQ", accent: "#0f766e", tint: "#f0fdfa" },
  h5ad: { label: "H5", accent: "#0f766e", tint: "#f0fdfa" },
  fasta: { label: "FA", accent: "#059669", tint: "#ecfdf5" },
  fastq: { label: "FQ", accent: "#059669", tint: "#ecfdf5" },
  bam: { label: "BAM", accent: "#0d9488", tint: "#f0fdfa" },
  vcf: { label: "VCF", accent: "#0d9488", tint: "#f0fdfa" },
  mp4: { label: "MP4", accent: "#db2777", tint: "#fdf2f8" },
  mp3: { label: "MP3", accent: "#db2777", tint: "#fdf2f8" },
};

const iconCache = new Map<string, string>();

function makeSvgUri(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

function folderIconUri(locked: boolean): string {
  const key = locked ? "folder:locked" : "folder:open";
  const cached = iconCache.get(key);
  if (cached) return cached;
  const fill = locked ? "#94a3b8" : "#3b82f6";
  const tab = locked ? "#64748b" : "#2563eb";
  const lockBadge = locked
    ? `<rect x="26" y="24" width="14" height="12" rx="2.5" fill="#475569"/><path d="M29.5 24v-2.5a3.5 3.5 0 0 1 7 0V24" fill="none" stroke="#475569" stroke-width="2.2"/><circle cx="33" cy="30" r="1.4" fill="#fff"/>`
    : "";
  const uri = makeSvgUri(
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 44 44">` +
      `<path d="M4 11a4 4 0 0 1 4-4h9.5l3.5 4H36a4 4 0 0 1 4 4v2H4z" fill="${tab}"/>` +
      `<rect x="4" y="13" width="36" height="24" rx="4" fill="${fill}"/>` +
      `<rect x="4" y="13" width="36" height="4" rx="2" fill="#ffffff" fill-opacity="0.18"/>` +
      lockBadge +
      `</svg>`,
  );
  iconCache.set(key, uri);
  return uri;
}

function fileIconUri(ext: string, locked: boolean): string {
  const norm = ext.toLowerCase();
  const key = `file:${norm}:${locked ? "1" : "0"}`;
  const cached = iconCache.get(key);
  if (cached) return cached;
  const spec = EXT_SPECS[norm] ?? {
    label: norm ? norm.slice(0, 4).toUpperCase() : "FILE",
    accent: "#64748b",
    tint: "#f8fafc",
  };
  const lockMark = locked
    ? `<circle cx="35" cy="35" r="7" fill="#475569"/><path d="M32.5 35v-1.6a2.5 2.5 0 0 1 5 0V35m-6 0h7v4.5h-7z" fill="#fff"/>`
    : "";
  const uri = makeSvgUri(
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 44 44">` +
      `<path d="M9 5a3 3 0 0 1 3-3h15l10 10v27a3 3 0 0 1-3 3H12a3 3 0 0 1-3-3z" fill="${spec.tint}" stroke="${spec.accent}" stroke-opacity="0.35" stroke-width="1.5"/>` +
      `<path d="M27 2v8a2 2 0 0 0 2 2h8z" fill="${spec.accent}" fill-opacity="0.22"/>` +
      `<rect x="6" y="23" width="26" height="12" rx="3" fill="${spec.accent}"/>` +
      `<text x="19" y="31.8" text-anchor="middle" font-family="Inter,system-ui,sans-serif" font-size="7.5" font-weight="700" fill="#ffffff">${spec.label}</text>` +
      lockMark +
      `</svg>`,
  );
  iconCache.set(key, uri);
  return uri;
}

/** Local offline icon resolver for SVAR `<Filemanager icons={...} />`. */
export function fileManagerIcon(file: FilePreview, _size: "big" | "small"): string | false {
  const meta = file as FilePreview & { writable?: boolean; readable?: boolean };
  const locked = meta.writable === false || meta.readable === false;
  if (file.type === "folder") return folderIconUri(locked);
  if (file.type === "file") {
    const ext = file.ext || (file.name?.includes(".") ? file.name.split(".").pop() ?? "" : "");
    return fileIconUri(ext, locked);
  }
  return false;
}

export interface FileManagerShellProps {
  rootLabel: string;
  compact?: boolean;
  /** Mount SVAR popups/modals inside this shell (needed inside Base UI Dialogs so focus traps stay happy). */
  portalRoot?: boolean;
  className?: string;
  children: ReactNode;
}

export function FileManagerShell(props: FileManagerShellProps) {
  const { i18n } = useTranslation();
  const isDark = useIsDarkTheme();
  const words = useMemo(
    () => buildLocaleWords(i18n.language || "en", props.rootLabel),
    [i18n.language, props.rootLabel],
  );
  const Theme = isDark ? WillowDark : Willow;
  return (
    <div
      className={`fm-svar-shell ${props.className ?? ""}`}
      data-compact={props.compact ? "true" : undefined}
      data-wx-portal-root={props.portalRoot ? "fm-svar" : undefined}
      // Allow SVAR's own ContextMenu to see un-prevented contextmenu events
      // (ContextMenuPolicy runs in capture phase), while still suppressing the
      // browser fallback menu in bubble phase if SVAR has no menu for a target.
      data-context-menu="native"
      onContextMenu={(event) => event.preventDefault()}
    >
      <Theme fonts={false}>
        <Locale words={words}>{props.children}</Locale>
      </Theme>
    </div>
  );
}
